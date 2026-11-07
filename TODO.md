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
4. **2D authoring** (done: `SpriteRenderer`, GameObject ▸ 2D Object, image
   drops). Next for 2D: draw the 2D grid behind sprites (Bevy draws 2D
   gizmos on top), sprite sheets / atlases, 2D physics colliders.
5. Fix the gaps the first two script-built games logged
   (games/capture_kit_scripted and games/arena_brawler FEEDBACK.md). Done:
   `instantiate`, held keys, children / parent / `child(..)`, `global_set` /
   `global_get`, `mouse_delta` / `lock_cursor`, create_prefab `path`.
   HUD bars / images and `follow` (world-space name plates), the typed
   script `set()` merge with color shorthands, failed `set()` warnings with
   script:line / object / component, Rhai notes in SCRIPTING.md. Left (see
   the FEEDBACK files):
   - `this.world_rotation` / world forward (rotation and `forward` are local);
   - CharacterController3d moves a child by world-space deltas;
   - enum errors and docs show struct-variant fields (ParticleEmitter shape);
   - `editor.spawn` schema lists `kind: "prefab"`;
   - prefab child order after create_prefab; instance root and prefab root
     share one name (ambiguous `find`);
   - `emit("burst")` by entity, not only by name;
   - `editor.script_api` lists Rhai built-ins.

Then the owner makes a game with the editor; their feedback comes first.

## Next

## Rules for working here
- Build and test with `cargo build --workspace` / `cargo test --workspace`
  (2 jobs, 2 test threads); never `-p` (it rebuilds Bevy with other features).
- UI tests: only through the editor's API (screenshots, synthetic input), never
  the real mouse or keyboard, and without moving or focusing the window.
- After a feature: smoke test, docs, commit, refresh `dist/`.
