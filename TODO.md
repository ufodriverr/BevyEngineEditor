# To do

What is being worked on and what comes next. Finished items move to
[DONE.md](DONE.md); the goal is in [GOAL.md](GOAL.md).

## In progress

**Owner's test session 1** (`TestingFeedbackHistory/FeedbackSession1`): make
it work like Unity, so Unity users can work in Bevy. In order:

Done: all of session 1 (see DONE.md). Next, while waiting for session 2
(from the owner's Unity screenshots in FeedbackSession1):
3. Unity's two-column Project window: folder tree left, contents right.
4. Hierarchy: the open scene as the top node (Unity's "Main" row).
5. Quality / Graphics settings (MSAA, shadows).
6. Owner's rule (global CLAUDE.md): code knows, it doesn't guess. Audit the
   editor for "remember the last value and compare" and interval re-checks:
   give each an explicit event, or a comment why none exists (another
   program's files). Done: Play / Stop / view switch (UiRequests), project.ron
   and the Code tab's file (refresh.rs). Next: one OS file watcher
   (notify-debouncer-full 0.7, already built for Bevy's file_watcher) on the
   project folder, so the editor knows which files changed (also files an
   LLM writes): replaces the Assets panel's 2 s folder re-read, scene_watch's
   poll, and the focus re-read of project.ron / the Code tab's file (held
   during Play until Stop; editor.refresh stays as a manual fallback). Then:
   the Hierarchy search refresh, the scripts' snapshot rebuild every 0.5 s,
   the Systems list capture every 2 s, code_errors' log read.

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
  `Last` that read the `Window` still see the editor window.
- Script lint: add rules as authors hit new Rhai traps (keep the scanner
  small; every rule needs a test and must stay quiet on the games' scripts).

## Rules for working here
- Build and test with `cargo build --workspace` / `cargo test --workspace`
  (2 jobs, 2 test threads); never `-p` (it rebuilds Bevy with other features).
- UI tests: only through the editor's API (screenshots, synthetic input), never
  the real mouse or keyboard, and without moving or focusing the window.
- After a feature: smoke test, docs, commit, refresh `dist/`.
