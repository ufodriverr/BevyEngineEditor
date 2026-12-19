# Porting Alien Cake Addict into the editor

Bevy's own `alien_cake_addict` showcase example (bevyengine/bevy v0.19.1,
MIT OR Apache-2.0, see [CREDITS.md](CREDITS.md)) runs inside
BevyEngineEditor with its own Rust code: port #2, a small 3D game built on
Bevy states (`Playing` / `GameOver`), glTF scenes, a seeded RNG and entity
ids kept in a resource. How it works in general:
[docs/GAME_CODE.md](../../docs/GAME_CODE.md).

Run it: `cargo run --bin bevy-editor -- --project games/alien_cake_addict` (the editor
loads the game's code and reloads it as you edit it) or `cargo run --bin alien-cake-addict-player` (the game alone).

## What changed in the game

All in [crates/alien_cake/src/lib.rs](crates/alien_cake/src/lib.rs):

1. `main()` became `AlienCakeAddictPlugin`: the same calls without
   `DefaultPlugins` and `run()`.
2. `Clone` + `Reflect` on its resources (`Game`, `BonusSpawnTimer`) and their
   field types (`Cell`, `Player`, `Bonus`), `#[reflect(Resource)]` on the
   resources, `Reflect` on `GameState` plus
   `.register_type_mutable_state::<GameState>()`.
3. A hand-written `Clone` for `Random`: rand 0.10's `ChaCha8Rng` has no
   `Clone`, so it copies the seed, stream and word position (the same
   numbers follow).

The game logic (about 400 lines) is unchanged. `export_game!` in `lib.rs` is what the editor loads; `src/bin/player.rs` is the
game on its own (`src/bin/editor.rs` is only for an editor without hot reload).

## Editor gaps the port found (all fixed in the editor, not in the game)

| What happened | Fix in the editor |
|---|---|
| Edit mode showed an empty world: the board, the alien and the light are built in `OnEnter(GameState::Playing)`, and the editor had gated the `StateTransition` schedule with the game's per-frame systems | `StateTransition` is not gated: a state's first entry happens at start-up like `Startup`; nothing changes the state before Play |
| The Hierarchy listed 295 "Scene Root"s, and after a game over + Stop every tile had its model twice: the glTF parts Bevy builds from each `WorldAssetRoot` were saved and restored as scene data | a `WorldAssetRoot` is an instance root like an imported model: its parts aren't scene data, a click on one selects the whole, and it is named after its file ("tile", "alien", "cakeBirthday") |
| Stop left the game in `GameOver` (Bevy's `State<GameState>` counted as an engine resource) | `State<S>` / `NextState<S>` of a game's state type are game resources: copied at Play, put back on Stop |
| The second Play crashed on the first arrow key: the game's `teardown` despawns everything at game over, Stop re-created the alien with a new id, and `Game.player.entity` still held the old one | Stop remaps entity ids inside the game's reflected components and resources (fields, `Option`, lists, tuples, enums, map keys and values) to the re-created objects |
| After a game over and Stop the scene showed as modified (the re-created objects have new ids) and the next edit made a bogus undo step | Stop rebases the undo history when ids changed: same scene, no undo step, still unmodified |
| Playing with the Scene view shown turned the editor's camera to the board: `focus_camera` points every `With<Camera3d>` at the cake, the editor's camera included (found porting Desk Toy) | the editor's own cameras and helpers are hidden from game code's queries while it runs (`EditorView` + `HiddenFromGame`), also on Play's first frame |
| The Resources tab listed `State<GameState>` without its value | the game registers its state type for reflection (`register_type_mutable_state`) |

Checked through the API with synthetic keys only: three Play → game over →
Stop rounds keep 294 tiles, one alien, the state back at `Playing`, no undo
steps and no "modified" marker; after Stop the arrow keys move the player
from (7, 10) to (9, 9).

## Still to do

- `Random` is not reflected (`ChaCha8Rng`), so the Inspector lists it by name
  only; Stop puts it back through its `Clone`.
- An unreflected game type that remembers entity ids is not remapped on Stop
  (only reflected types are walked).
