# To do

What is being worked on and what comes next. Finished items move to
[DONE.md](DONE.md); the goal is in [GOAL.md](GOAL.md).

## In progress

Port the owner's Rust games into the editor **by adapting their code** (not
rewriting them in scripts); whatever is hard to port is an editor gap to fix.
How it works: [docs/GAME_CODE.md](docs/GAME_CODE.md).

1. **Capture Kit** (`games/capture_kit`, see its PORTING.md): runs with its
   own code, plays in the Game view, Play/Stop gives the same world every
   time; mouse-look and its Quit button behave in the editor; Ctrl+R
   recompiles its code (edited in the Code tab, errors marked on their
   line); every component is reflected (Inspector, live edits); the packaged
   build runs; its herds show as Scene gizmos. Its world stays code-built
   (its content checks need the data in world.ron).
2. **Alien Cake Addict** (`games/alien_cake_addict`, Bevy's showcase example,
   see its PORTING.md): runs with its own code, its state-built world shows
   while editing, game over → Stop → Play works with entity ids remapped.
3. **Next: 2D.** Bevy's `breakout` showcase as port #3, which needs the editor
   to handle 2D games: a game's `Camera2d` adopted as a game camera (2D
   render graph), a 2D Scene view mode (orthographic, pan / zoom, XY grid),
   sprite picking by bounds.
4. Fix the gaps the first two script-built games logged
   (games/capture_kit_scripted and games/arena_brawler FEEDBACK.md): children
   from scripts, data across scenes, HUD bars / images, world-space text,
   mouse look, create_prefab file name, …

Then the owner makes a game with the editor; their feedback comes first.

## Next

## Rules for working here
- Build and test with `cargo build --workspace` / `cargo test --workspace`
  (2 jobs, 2 test threads); never `-p` (it rebuilds Bevy with other features).
- UI tests: only through the editor's API (screenshots, synthetic input), never
  the real mouse or keyboard, and without moving or focusing the window.
- After a feature: smoke test, docs, commit, refresh `dist/`.
