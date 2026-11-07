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
3. **Breakout** (`games/breakout`, Bevy's showcase example, see its
   PORTING.md): the first 2D game; the editor got a 2D Scene view, 2D game
   cameras and sprite picking for it.
4. **Game Menu** (`games/game_menu`, Bevy's showcase example, see its
   PORTING.md): the first game made of bevy_ui screens and two state
   machines; synthetic clicks reach a game's buttons, and Stop puts back
   start-up UI with its state-scoped despawns.
5. **Loading Screen** (`games/loading_screen`, Bevy's showcase example,
   see its PORTING.md): levels loaded by one-shot systems, glTF loaded
   while playing, two game cameras composited, a render sub-app system.
6. **Contributors** (`games/contributors`, Bevy's showcase example, see its
   PORTING.md): 1000 sprites bouncing off the window bounds, a seeded RNG,
   `git log` at start-up. No new gaps.
7. **Desk Toy** (`games/desk_toy`, Bevy's showcase example, see its
   PORTING.md): a draggable logo with googly eyes on a transparent,
   undecorated, always-on-top window.
8. **2D authoring** (done: `SpriteRenderer`, GameObject ▸ 2D Object, image
   drops, the grid behind sprites, sprite sheets + SpriteAnimation, 2D
   physics on sprites).
9. Fix the gaps the first two script-built games logged
   (games/capture_kit_scripted and games/arena_brawler FEEDBACK.md). Done:
   `instantiate`, held keys, children / parent / `child(..)`, `global_set` /
   `global_get`, `mouse_delta` / `lock_cursor`, create_prefab `path`.
   HUD bars / images and `follow` (world-space name plates), the typed
   script `set()` merge with color shorthands, failed `set()` warnings with
   script:line / object / component, Rhai notes in SCRIPTING.md, world-space
   rotation / forward / look_at and character controllers under a parent.
   All logged gaps are done; new ones go here.

Then the owner makes a game with the editor; their feedback comes first.

## Next

Found while playing and profiling the games (2026-11-07):
- The game's screen (`game_screen.rs`) covers state transitions,
  `FixedUpdate` and `Update`: game systems in `Startup`, `PostUpdate` or
  `Last` that read the `Window` still see the editor window. With a fixed
  resolution other than the project's in the aspect menu, a 2D camera still
  shows the project window's area (it is measured once, when adopted).
- A Project Settings window (Unity's Player Settings) for `project.ron`:
  name, startup scene, window size, `transparent_window`, source folders.
  It is edited by hand or in the Code tab today.
- A game's `ClearColor` also colors the Scene view (the editor camera
  clears with the global color); Unity's Scene view keeps its own.
- Script lint: add rules as authors hit new Rhai traps (keep the scanner
  small; every rule needs a test and must stay quiet on the games' scripts).

## Rules for working here
- Build and test with `cargo build --workspace` / `cargo test --workspace`
  (2 jobs, 2 test threads); never `-p` (it rebuilds Bevy with other features).
- UI tests: only through the editor's API (screenshots, synthetic input), never
  the real mouse or keyboard, and without moving or focusing the window.
- After a feature: smoke test, docs, commit, refresh `dist/`.
