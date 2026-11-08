# Code navigation

The editor indexes the source files of the project (standalone) or of the game it is
attached to, so you can see where a component, resource, system or plugin is defined
without leaving the editor.

## What gets indexed

| Mode | Folders |
|---|---|
| Standalone | the project folder (`assets/scripts/*.rhai`, `assets/shaders/*.wgsl`, `*.ron`, `*.toml`, any `.rs`), plus `EditorPlugin::with_source_dir(..)` folders |
| Attached | `EditorPlugin::with_source_dir(..)` folders if given; else the cargo workspace around `CARGO_MANIFEST_DIR` (set by `cargo run`); else the workspace around the current directory |

When the game is not started with `cargo run`, point the editor at the source explicitly:

```rust
app.add_plugins(editor::EditorPlugin::attached().with_source_dir(env!("CARGO_MANIFEST_DIR")));
```

File types: `.rs`, `.rhai`, `.wgsl`, `.ron`, `.toml`. Like git, the index leaves out what the
project ignores: `.gitignore` files (also nested ones), `.ignore` and `.git/info/exclude`, even
in a copy that isn't a git checkout. So vendored dependency copies, release / review folders and
decompiled dumps listed there don't flood search and Go to Definition. Also skipped: `target`,
`node_modules`, `dist`, `build`, `screenshots` and every folder whose name starts with `.` or `_`
(for example `.git` and data dumps such as `_data`). Files over 2 MB are listed but not parsed;
the walk stops after 200,000 directory entries.

Symbols, found by a line-based scanner (no compiler involved):

- Rust: `struct` / `enum` / `union` / `trait` / `type` / `fn` (methods get their `impl` type, so
  they show as `Type::method`) / `const` / `static` / `mod` / `macro_rules!` / `impl` blocks, with
  `pub(crate)`, generics, `async` / `const fn`, attributes and `///` doc comments. `#[derive(..)]`
  names are recorded, so components and resources can be filtered.
- `impl Plugin for X` → a **plugin** symbol.
- `.add_systems(Schedule, (a, b.after(c)).chain())` → a **system registration** per system fn
  (`a`, `b`), remembering the schedule; `.add_observer(f)` likewise. `.add_plugins(..)` → a
  **plugin registration** per plugin.
- Rhai: `fn` / `private fn` / top-level `const`. WGSL: `fn` (with `@vertex` / `@fragment` /
  `@compute` tags), `struct`, `alias`, module-scope `const` / `override` / `var`.

The index is built on a background thread that then sleeps until the OS reports a change
under an index root (its own `notify` watch, without a file-id cache so build output isn't
walked up front; `target`, `.git` and other skipped folders are filtered out); only files
whose modification time changed are parsed again. The ⟳ button re-parses everything.

Files are parsed on up to 4 threads. Measured on the user's games (dev profile, warm file cache;
the very first cold read took 0.8–3.7 s single-threaded):

| Workspace | Files | Lines | Symbols | Components / Resources | Full build | Re-check (walk + compare) |
|---|---|---|---|---|---|---|
| capture-kit-bevy | 63 | 16.7k | 1,309 | 106 / 52 | 10 ms | 30 ms |
| dungeonborne-bevy | 194 | 62.3k | 4,522 | 201 / 140 | 32 ms | 10 ms |
| dmon-1-bevy | 141 | 93.4k | 5,676 | 93 / 22 | 42 ms | 21 ms |
| s4league-bevy | 157 | 64.0k | 3,749 | 206 / 82 | 42 ms | 72 ms |
| jade-cocoon-bevy | 213 | 179.5k | 11,634 | 33 / 88 | 69 ms | 81 ms |

A symbol search over jade-cocoon takes about 1 ms. Reproduce with the ignored test
`source_index::tests::index_user_repos` (`cargo test --workspace --lib index_user_repos -- --ignored --nocapture`).

## The Code tab

Window ▸ 📄 Code (in the default layout it sits next to Assets / Console).

- **Left:** a symbol search box (exact > prefix > substring > fuzzy subsequence match; `Type::fn`
  narrows by container; ⏷ picks a kind filter: types, components, resources, functions, plugins,
  system registrations). Hovering a result shows its declaration, derives and doc comment. With
  an empty search box the left side is a file tree of the indexed folders.
- **Right:** the file with line numbers and syntax highlighting (Rust, Rhai, WGSL, RON, TOML).
  The target line of a jump is highlighted and scrolled into view; click a line number to mark a
  line. **Ctrl+F** finds in the file (Enter / Shift+Enter step through matches). **☰ Outline**
  lists the file's symbols. **Open in VS Code** runs `code -g file:line` (falls back to the
  OS default app).
- **Go to Definition:** hold **Ctrl** over a name to underline it and see a card with what it
  is, where it is declared, its declaration line and doc comment; **Ctrl+click** it (or put the
  text cursor on it and press **F12**) to open the declaration. Several declarations with the
  name open a list to pick from, nearest first: this file, then this crate, then the others;
  types come before fns, and an `impl` block only when nothing else has the name. **Alt+Left**
  or ◀ goes back to where you were (up to 50 steps). It works by name in Rust, Rhai and WGSL
  files of the indexed folders (no type checking, so `new` lists every `new`).
- **Find References:** right-click a name (Go to Definition / Find References), or press
  **Shift+F12** at the text cursor. The left side then lists every use of the name, grouped by
  file, with the line and the name underlined; ◆ marks a declaration. Click a line to open it
  (Alt+Left comes back); ✖ or typing in the search box returns to the file tree. It is a
  whole-word match outside comments and strings, run in the background (about 50 ms for 200
  files); like Go to Definition it goes by name, so other items with the same name show up
  too. In the Inspector, a component's 🔗 "Used by" list ends with **Find all references**,
  which opens the same list for the component's type. `editor.find_references` gives the LLM
  the list (with `show: true` it also opens it in the Code tab for you).
- **Editing:** `.rhai`, `.wgsl` and `.ron` files are editable in place; **Ctrl+S** or 💾 Save
  writes them, and the asset watcher hot-reloads scripts and shaders in the running scene.
  Line endings (LF / CRLF) are kept. If a file changes on disk while you have no edits, it
  reloads; with edits, a warning offers to reload. The project's own Rust and TOML files (a
  game's code, docs/GAME_CODE.md) are editable too: **Ctrl+R** saves the open one and
  recompiles the game; a compile error is marked on its line like a shader's. Other Rust
  sources (Bevy, other indexed repos) are read-only.
- **Completion (Rhai):** while typing a name (2+ letters, or right after `.`) a list pops up
  with the script API (functions, then `this.` methods and properties after a dot, each with
  its signatures), keywords and callbacks, words already in the file, and component names
  inside `get("`, `set("`, `add("`, `remove("`, `has("`. ↑ / ↓ pick, Enter or Tab insert, Esc
  closes. Under the list, the selected API entry says what it does. Known names come before
  the file's own words that match as well, and words in comments and strings are not offered.
  The API list comes from the script engine itself (`editor_runtime::script_api`, filled by the
  scripting plugin), so it never drifts from what scripts can really call.
- **Script API hover (Rhai):** **Ctrl+hover** a built-in such as `play_sound`, `find` or
  `this.translate` for a card with its signatures and what it does. The one-line docs live next
  to the functions (`DOCS` in `crates/scripting/src/api.rs` and `physics.rs`); a test fails when
  a new function has none, and `editor.script_api` returns them to the LLM too.

## The Code Map tab

A game's architecture at a glance, built from the index in ~40 ms (dmon: 125 systems):

- **Groups:** every `impl Plugin for X` (🔌) and every other fn that calls `add_systems` /
  `add_observer` / `add_plugins` (ƒ: fn-style plugins such as `pub fn plugin(app: &mut App)`,
  `main`, setup helpers), with its file and line and the plugins it adds (click one to show it).
- **Systems:** per group, each registered system with its schedule (`Update`, `FixedUpdate`,
  `OnEnter(Screen::Title)`, `observer`), a link to its definition and ⚙ to the `add_systems` line.
  A big group (over 24 systems from 3+ modules, typically the game's main plugin) is split by the
  module each system is defined in, biggest first: dungeonborne's ClientPlugin reads `flow` 12,
  `menus` 12, `effects` 10, `combat_view` 9 … instead of one list of 160.
- **Data:** what each system's signature touches, coloured: *writes* (`&mut T`, `ResMut<T>`,
  `MessageWriter<T>`, `NextState<T>`), *reads* (`&T`, `Res<T>`, `MessageReader<T>`, `On<T>`),
  *filters by* (`With`, `Without`, `Changed`, `Added`, `Has`); ⚡ = takes `Commands`, 🌐 = exclusive
  (`&mut World`). Click a type to show every system that uses it.
- **Running:** a green dot marks systems that are in a schedule right now (attached to a running
  game, or the editor's own app); *Running only* hides the rest.
- **Scripts:** every `.rhai` file with the objects in the open scene that use it (click one to
  select it), its fns (callbacks in bold), the components it reads / writes (`get` / `has_component`
  / `set` / `add` / `remove("T")`, `this.position` / `rotation` / `scale` = Transform, `this.color` =
  MaterialSpec, `set_text` = HudText, `set_bar` = HudBar, `emit` = ParticleEmitter), its `param(..)`s, what else it does
  (`plays "audio/coin.ogg"`, `spawns "cube"`, `finds "Sparkle"`, `destroys objects`) and the
  messages it sends (`"hello" to Ball`, `"game_over" to everyone`).
- **Messages are linked:** each send shows where it is handled (`→ door.rhai:12`, the line of the
  `on_message` check), and each script lists what its `on_message` receives (`name == "hit"`,
  `switch name { "hit" => .. }`; no check = any message) with the scripts that send it
  (`← lever.rhai:30`). A send to an object by name is checked against the open scene: only the
  scripts on objects with that name count, so `⚠ the scripts on "Ball" do not handle "hello"`
  or `⚠ no object named "Ball"` point out messages that go nowhere. `editor.code_map` returns the
  same as `handled_by` / `note` per send and `receives` per script.
- The filter matches plugin, system, schedule and type names, and script names, data, messages and objects.

A registration's system is resolved with its written module path (`model_view::turn` must live in a
module ending in `model_view`), preferring the registration's own file, module and crate, so a
same-named fn in another crate is not picked (`code_map.rs::resolve_system`).

## Search everything (Ctrl+K)

Ctrl+K (or Edit ▸ Search…) opens one search box for scene objects, asset files, code symbols
(structs, fns, plugins, Rhai and WGSL fns from the index) and editor commands. Ranking is exact >
prefix > word prefix > substring > fuzzy (only on names); among code symbols, ones in test files
come last and types / plugins before functions, the query's exact case first. `>` limits it to commands, `o:` objects,
`a:` assets, `c:` code. ↑ / ↓ and Enter: an object is selected and framed, a code symbol opens in
the Code tab at its line, a scene opens, a script or shader opens in the Code tab, any other asset
is shown in the Inspector and the Assets panel. `editor.search` returns the same results
(`quick_search.rs`; the asset list is cached for a few seconds). Its commands
come from the editor's command table (`ui/commands.rs`).

## Jump-to-source buttons

- **Inspector:** a 📄 button on a component card's header opens the type's definition in the Code
  tab. A type in the index (the project, a game's crates) opens there, with its doc comment on
  hover; any other one opens from its crate's folder, read-only: Bevy's and other dependencies'
  source in Cargo's registry (the version in the editor's Cargo.lock), and the editor's own
  components (`GameCamera`, `ColorAdjustments`…) in its workspace when it runs from its source
  checkout (`type_source.rs`: the reflected type path names the module, so
  `bevy_post_process::effect_stack::vignette::Vignette` is `src/effect_stack/vignette.rs`).
- **Systems:** each system row gets 📄 (the system fn) and ⚙ (the `add_systems` line that
  registers it; the tooltip names the schedule). System names are full paths
  (`my_game::player::move_player`); the module path disambiguates fns with the same name.
- **Resources / States:** 📄 next to the type path (for `State<Screen>` the button opens `Screen`).
- **Used by (🔗):** next to 📄 on component cards and resources. It lists every function in the
  index that uses the type and how, strongest first, each a link to its line:
  *writes* (`&mut T`, `Mut<T>`, `ResMut<T>`, `MessageWriter<T>`, `NextState<T>`), *reads* (`&T`,
  `Ref<T>`, `Res<T>`, `MessageReader<T>`, `Query<T>`), *filters by* (`With`, `Without`,
  `Changed`, `Added`, `Has`, `Or`), or *creates / removes* (`T { .. }`, `T::new(..)`,
  `remove::<T>()` in the body). Lifetimes and paths are understood (`&'a mut crate::x::T`);
  `Assets<T>`, `Option<T>` and `Handle<T>` are looked through. Rhai scripts count through
  `get / has_component` (reads) and `set / add / remove` (writes) with the type's name.
  It reads signatures, not the running schedules (Bevy keeps a system's access private), so it
  also finds code that is not running; uses behind type aliases or custom `SystemParam`s are
  missed. On the dmon codebase (93 components) analysing every component took 2.3 s, and each
  result is cached until the index changes (`type_uses.rs`).
- **Console and script errors:** a log line that names a file (`scripts/x.rhai: … (line 5, position 27)`,
  `src/main.rs:42:9`, `shaders/water.wgsl:12:5`) gets a 📄 that opens it at that line; so does
  `last_error` in a running script's ScriptState card. Relative paths are looked up in the
  assets folder, then in the indexed sources (`ui/source_links.rs`).

## LLM API

- `editor.find_symbol {query, kind?, limit?}` → `[{name, kind, file, rel, line, doc, detail, module, derives?, container?}]`
- `editor.code_map {filter?, limit?}` → `{groups: [{name, kind, at, doc, plugins_added, systems: [{name,
  schedule, writes, reads, filters, commands, exclusive, running, defined_at, registered_at}]}], group_count,
  system_count, build_ms}`: the Code Map above. The first call to make on an unfamiliar game.
- `editor.type_uses {type, limit?}` → `{type, count, uses: [{function, access, file, rel, line, snippet}]}`:
  the "Used by" list above, e.g. `{"type": "Player"}` to see which systems move or read the player.
- `editor.read_source {path, line?, context?, show?}` → `{path, start_line, end_line, total_lines, text}`;
  `text` has line numbers and `>` on the requested line. `path` may be absolute, relative to an
  indexed folder, a unique file name (`player.rs`) or `file.rs:42`. Only files inside the indexed
  folders can be read, plus the crate source files `editor.type_source` names. `show: true` also
  opens the file in the Code tab.
- `editor.type_source {type}` → `{type, path, line, origin: indexed|crate}`: where a type is
  defined, by type path or the short name of a registered type (`Vignette`, `GameCamera`); the
  Inspector's 📄 lookup. Follow up with `editor.read_source`.

## Limits

The scanner is heuristic: macros that generate items, items declared mid-line, and
`add_systems` calls built from variables are not seen; a system registered through a helper fn
links to the helper's call site only if it uses `add_systems` directly. Generic and closure
systems link by fn name.
