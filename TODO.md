# To do

What is being worked on and what comes next. Finished items move to
[DONE.md](DONE.md); the goal is in [GOAL.md](GOAL.md).

## In progress
- [ ] Find widgets by label for the LLM (egui AccessKit tree), so UI tests do
      not need pixel coordinates.

## Next
- [ ] Prefab overrides: edits to objects inside an instance are lost today (the
      Inspector warns); record them like Unity's overrides.
- [ ] Material file edits in undo (they are written to the file, not undone).
- [ ] Comments in a `.material.ron` file are lost when the editor saves it.
- [ ] Code Map: link scripts' `send` to the scripts whose `on_message` handles
      the message.

## Rules for working here
- Build and test with `cargo build --workspace` / `cargo test --workspace`
  (2 jobs, 2 test threads); never `-p` (it rebuilds Bevy with other features).
- UI tests: only through the editor's API (screenshots, synthetic input), never
  the real mouse or keyboard, and without moving or focusing the window.
- After a feature: smoke test, docs, commit, refresh `dist/`.
