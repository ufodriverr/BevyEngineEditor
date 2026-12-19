# Contributing

Thanks for looking. This is a hobby project shared as it is; issues and pull requests are welcome, answers may
be slow.

## Setting up

- Rust (stable, recent) and, on Linux, [Bevy's system packages](https://github.com/bevyengine/bevy/blob/main/docs/linux_dependencies.md).
- `cargo build --workspace` once (long: it compiles Bevy), then `cargo run --bin bevy-editor`.
- Always build and test through the whole workspace, never with `-p`: a single crate resolves other Bevy
  features, which rebuilds Bevy.

## Before a pull request

- `cargo test --workspace` passes (`--lib` is the quick part).
- With the editor running: `python tools/api_smoke_test.py --url http://127.0.0.1:15702` for changes to the
  remote API.
- With the editor running on a game with Rust code (`cargo run --bin bevy-editor -- --project
  games/arena_test`, and once more with `--project sample_project`, which is a package of its own):
  `python tools/reload_smoke_test.py` for changes to the code reload (`crates/editor/src/hot_reload`,
  `crates/runtime/src/game_code.rs`). It edits a source file of the game, checks each kind of reload and puts
  the file back.
- Changed an `editor.*` method's help or parameters? Regenerate the table in `docs/LLM_CONTROL.md` with
  `bevy-editor-mcp docs`.
- Docs follow the code: the matching file in `docs/`, a line in `CHANGELOG.md` for what users will notice.
- UI changes: say how you checked them (a screenshot through `editor.screenshot` is ideal).

## Where things are

`docs/ARCHITECTURE.md` describes the crates, the scene format, undo and play mode. `AGENTS.md` is the short
version for coding agents and works for people in a hurry too. `TODO.md` lists what is open.

## License

By contributing you agree that your contribution is licensed as the project is: MIT OR Apache-2.0.
