# Changelog

What changed for people who use the editor. The full history of finished work is in [DONE.md](DONE.md).

## Unreleased

### Added
- **A project's Rust game code reloads inside the running editor.** Saving a `.rs` file (or Recompile Game
  Code, Ctrl+R) builds the game's library in the background and swaps it in between two frames: the window,
  scene, selection, undo history and unsaved changes stay. Edits to function bodies are incremental builds
  (about 2 s for a 3,500 line game, 13 s for a 12,000 line one on 4 cores); edits to types build the game's
  crates in full, and the status bar names the files that made it so. A compile error leaves the loaded code
  running; a build that finishes during Play loads on Stop. See [docs/GAME_CODE.md](docs/GAME_CODE.md).
- Project Settings ▸ **Fast code builds** (`fast_code_builds`): the game's own Rust code is compiled
  unoptimized for the editor, about half the build time after an edit.
- `bevy-editor --new-game "My Game"` creates a game project with Rust code in `games/` and opens it
  ([docs/FIRST_GAME.md](docs/FIRST_GAME.md) walks through it). In the editor: **File ▸ New Game Project…** and
  **File ▸ Open Project…** (the editor restarts on the chosen project); for an LLM `editor.new_game`,
  `editor.open_project` and `editor.projects`.
- File ▸ Auto Recompile Game Code (on by default) turns building on save off and on.
- The MCP tool `editor_recompile` waits for the build and the reload and answers with the result (`loaded`,
  or `failed` with rustc's errors); from a shell, `bevy-editor-mcp call recompile '{"wait": true}'`.
- `editor.recompile` takes `clean` (build under a new identity); `editor.info` has `game_code.mode`,
  `generation`, `pending`, `needs_restart`, `last_reload` and a `build` section for Build Game's player.
- `tools/reload_smoke_test.py`: with the editor open on a game, checks every kind of code reload through the
  API (also the way to check hot reload on Windows or macOS).
- `cargo editor --project <folder>` (an alias for `cargo run --bin bevy-editor --`).
- LICENSE files, CONTRIBUTING.md, AGENTS.md, this changelog and a CI workflow.

### Changed
- The editor links Bevy as a shared library by default (`editor_app` feature `hot_reload`). Start it with
  `cargo run --bin bevy-editor`; a self-contained editor is `cargo build --workspace --no-default-features`.
- A game crate is `crate-type = ["rlib", "cdylib"]` with `editor_runtime::export_game!(Plugin)` in its
  `lib.rs`, and opens in the stock editor. A game's own editor binary is only needed without hot reload and
  is behind the crate's `own_editor` feature (so the workspace no longer links one editor per game).
- Build Game in an editor with hot reload builds the player on its own (statically linked); the first time
  this is a build of Bevy and runs in the background (in `target/standalone`, apart from the editor's builds).
- `.mcp.json` names the MCP server by a path relative to the repository instead of one machine's folder.

### Fixed
- The project's file watcher no longer takes a program reading a file for a change (on Linux this could start
  builds in a loop).
- Importing into a folder named like a drive (`C:/x`) is refused on every platform, not only on Windows.
- `bevy-editor-mcp call … | head` no longer ends with a panic message when the reader stops early.
