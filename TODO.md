# To do

What is being worked on and what comes next. Finished items move to
[DONE.md](DONE.md); the goal is in [GOAL.md](GOAL.md).

## In progress

Dogfooding: make real games in the editor, the way a user would (editor API,
scripts, prefabs, shaders), and fix every gap they show. Each game lives in
`games/<name>/` (an editor project); every problem found goes into
[games/FEEDBACK.md](games/FEEDBACK.md) and is fixed or explained.

1. **Capture Kit slice** (from `capture-kit-bevy`, the owner's own MIT kit):
   island, third-person player (move, sprint, jump, stamina), creatures from
   primitives with wander / notice / flee AI, HP and melee hits, throwing
   orbs with a capture chance and shakes, party HUD, gathering and crafting
   orbs.
2. **Importer for Bevy games made outside the editor**: run the game
   attached and capture its live world into an editor scene + project
   (assets copied, its reflected components usable), on top of `--source`
   for the code. Tested on capture-kit-bevy. The game's Rust logic stays
   Rust; the importer brings its world, assets and code into the editor.
3. **Arena brawler** with the mechanics of `dungeonborne-bevy` (classes,
   abilities, enemies, loot), original content.
4. **Third-person action shooter** with the movement of `s4league-bevy`
   (dash, wall jump, sword and gun), original map and characters.

Then the owner makes a game with the editor; their feedback comes first.

## Next

## Rules for working here
- Build and test with `cargo build --workspace` / `cargo test --workspace`
  (2 jobs, 2 test threads); never `-p` (it rebuilds Bevy with other features).
- UI tests: only through the editor's API (screenshots, synthetic input), never
  the real mouse or keyboard, and without moving or focusing the window.
- After a feature: smoke test, docs, commit, refresh `dist/`.
