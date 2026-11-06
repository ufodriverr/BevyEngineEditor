# To do

What is being worked on and what comes next. Finished items move to
[DONE.md](DONE.md); the goal is in [GOAL.md](GOAL.md).

## In progress

## Next
- [ ] Prefab overrides for added / deleted objects inside an instance (component
      changes are done).
- [ ] Rhai completion, next step: the fields of a component after
      `this.get("Name").` and a signature hint while typing a call's arguments.
- [ ] Script debugging, next steps: keep breakpoints in the session file, move
      them with the lines when the script is edited, conditional breakpoints.

## Rules for working here
- Build and test with `cargo build --workspace` / `cargo test --workspace`
  (2 jobs, 2 test threads); never `-p` (it rebuilds Bevy with other features).
- UI tests: only through the editor's API (screenshots, synthetic input), never
  the real mouse or keyboard, and without moving or focusing the window.
- After a feature: smoke test, docs, commit, refresh `dist/`.
