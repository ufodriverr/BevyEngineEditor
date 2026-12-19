# Changelog

What changed for people who use the editor. The full history of finished work is in [DONE.md](DONE.md).

## 0.1.0 (2026-12-19)

The first public release. Source only: build it with `cargo run --bin bevy-editor` ([README](README.md#quick-start)).

### Added
- **A project's Rust game code reloads inside the running editor.** Save a `.rs` file and press ⟳ Recompile
  (Ctrl+R; with Preferences ▸ Auto Recompile on, saving is enough): the editor builds the game's library in
  the background and swaps it in between two frames: the window, scene, selection, undo history and unsaved
  changes stay. Edits to function bodies are incremental builds (about 2 s for a 3,500 line game, 13 s for a
  12,000 line one on 4 cores); edits to types build the game's crates in full, and the status bar names the
  files that made it so. A compile error leaves the loaded code running; a build that finishes during Play
  loads on Stop. See [docs/GAME_CODE.md](docs/GAME_CODE.md).
- **Scripts in Rust in a project of your own, anywhere on disk** ([docs/RUST_SCRIPTING.md](docs/RUST_SCRIPTING.md)):
  the project folder is a cargo package (Assets ▸ ➕ ▸ Rust Script makes it), systems are registered by
  attribute (`#[system(Update)]`), and only your crate compiles: the engine is in two DLLs. Such a project
  reloads in place too: the editor builds the project's own editor when the project first opens, restarts
  into it once, and from then on Recompile loads the changed code without a restart (about 4 s for a body
  edit and 20 s for a type edit in the sample project's 12 scripts at the configured 2 cargo jobs, 12 s at 8;
  the swap itself takes about 50 ms; Windows 11).
  Projects made before this get the two lines they need (`[lib] crate-type` in `Cargo.toml`,
  `engine::export_game!(plugin);` in `src/lib.rs`) written by the editor when they open.
- **The Project Hub**: `bevy-editor` without `--project` shows the recent and bundled projects, Open, Open
  Other… and New Project… (name, location, template; **Third Person (Rust)** is a small game to start from).
- Project Settings ▸ **Fast code builds** (`fast_code_builds`): the game's own Rust code is compiled
  unoptimized for the editor, about half the build time after an edit.
- `bevy-editor --new-game "My Game"` creates a game project with Rust code in `games/` (the engine's
  workspace) and opens it ([docs/FIRST_GAME.md](docs/FIRST_GAME.md) walks through it); for an LLM
  `editor.new_game`, `editor.open_project` and `editor.projects`. In the editor, File ▸ New Project… and
  Open Project… go to the Project Hub.
- Edit ▸ Preferences ▸ Auto Recompile (off by default, `editor.preferences {"auto_recompile": true}`): a
  saved code file starts the build by itself.
- The MCP tool `editor_recompile` waits for the build and the reload and answers with the result (`loaded`,
  or `failed` with rustc's errors); from a shell, `bevy-editor-mcp call recompile '{"wait": true}'`.
- `editor.recompile` takes `clean` (build under a new identity); `editor.info` has `game_code.mode`,
  `generation`, `pending`, `needs_restart`, `last_reload` and a `build` section for Build Game's player.
- `tools/reload_smoke_test.py`: with the editor open on a game, checks every kind of code reload through the
  API. It passes on Linux and, since 2026-12-19, on Windows 11 (a workspace game, the sample project and a
  project made from a template); macOS is not checked yet.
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
- A game's player binary is named `<game>-player` (`arena-test-player`, was `arena-test`): on Windows the
  library and a binary of the same name wrote the same `.pdb` file.
- The tools that fill `dist/` no longer need one machine's delete helper: without it they leave stale files
  in place and list them.

### Fixed
- The project's file watcher no longer takes a program reading a file for a change (on Linux this could start
  builds in a loop).
- Importing into a folder named like a drive (`C:/x`) is refused on every platform, not only on Windows.
- `bevy-editor-mcp call … | head` no longer ends with a panic message when the reader stops early.
- After a reload, a script's `#[ui_callback]` functions no longer fail with "another function has that name
  already": each loaded library registers only its own scripts, and the callbacks of the old one go with it.
