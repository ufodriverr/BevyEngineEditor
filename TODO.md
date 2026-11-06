# To do

What is being worked on and what comes next. Finished items move to
[DONE.md](DONE.md); the goal is in [GOAL.md](GOAL.md).

## In progress

## Next
- [ ] Prefab overrides: edits to objects inside an instance are lost today (the
      Inspector warns); record them like Unity's overrides, with Apply / Revert.
- [ ] Quick open (Ctrl+P): jump to any asset, scene object, script fn or Rust
      symbol by typing part of its name.
- [ ] Code tab: completion for Rhai scripts (the editor's script API, component
      names and their fields).
- [ ] Script debugging: breakpoints and stepping in Rhai scripts while playing,
      with the variables shown.

## Rules for working here
- Build and test with `cargo build --workspace` / `cargo test --workspace`
  (2 jobs, 2 test threads); never `-p` (it rebuilds Bevy with other features).
- UI tests: only through the editor's API (screenshots, synthetic input), never
  the real mouse or keyboard, and without moving or focusing the window.
- After a feature: smoke test, docs, commit, refresh `dist/`.
