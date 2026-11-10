# Goal

A working editor for Bevy that feels like Unity and that an LLM (Claude) can
drive through an API. In the owner's words:

> Working Editor for Bevy Engine, like Unity, which also can be controlled by
> LLM (aka you, Claude).

> Shaders / Components / Scripting, full package, everything. It is supposed to
> feel like a proper game engine which I can actually see and analyze and
> reference things in code and so on. Also really focus on proper architecture
> of this project and optimization: the editor should run well, with the
> ability to "play" like Unity does.

The neighbouring folders (`dmon-1-bevy`, `dungeonborne-bevy`, …) are Bevy games
the owner wants to understand without reading them line by line: the editor
should open them (`--source <folder>`, or attached) and explain their code.

## What "done" means

- **Edit:** a Scene view with gizmos, a Hierarchy, an Inspector for every
  component, Assets, prefabs, materials, undo/redo, multi-select, saving.
- **Play:** Play / Pause / Step / Stop like Unity, with the Game view, scripts,
  physics and gameplay components, and a scene that is unchanged after Stop.
- **Code:** browse, search and jump to any game's code; see which systems use
  which data (Code Map, "Used by"); scripts and shaders edited in the editor.
- **LLM:** every editor action available through `editor.*` (BRP, MCP, CLI),
  covered by `tools/api_smoke_test.py`.
- **Fast:** the idle editor at vsync, edits and undo fast on big scenes, the
  Profiler showing where time goes.
- **Shipped:** a release build in `dist/BevyEngineEditor/` that runs on its own.

## The owner's final test

What the owner will need for sure (2026-11-08): trigger collisions and
collision events, Static and Dynamic rigid bodies, raycasts, terrain, a
built-in level designer (scatter objects with a brush and random values,
objects that follow curves; curves in general), NavMesh, ProBuilder-like
modeling ("mini Blender": create meshes, boolean operations), an IK system
(foot planting, hands / head following targets, multi-chain IK), "and many
more". Every tool has to be usable by the owner in the UI and by an LLM
through `editor.*`. Porting base mechanics of the owner's games into the
engine (an arena shooter, the creature-capture kit) shows what is missing.

## Scripting is Rust (owner, 2026-11-10)

> Coding/Scripting with Rust with BevyAPI and so on, like Unity does with C#
> ... we cannot rely on rhai scripting cos it kills whole idea of Bevy as a
> Rust based engine ... be it inside we have own Coding tab or user is forced
> to use VS Code i dont care, goal is to actually use Rust, to have all
> advantages of Rust Bevy Engine.

And on recompiling: "maybe its possible to somehow do incremental recompile,
aka only those things that changes".

Done means: in any project (the `dist` sample project too) the owner creates
a Rust script from the editor, writes plain Bevy code in VS Code with
autocomplete, saves, and a few seconds later the editor runs the new code:
components in Add Component and the Inspector, systems in Play, compile
errors in the Console with file and line. Only the changed game code
compiles; the engine is never rebuilt or relinked for a script change. The
built game runs the same code. Rhai stays only as an optional extra.

Progress: [DONE.md](DONE.md). Next steps: [TODO.md](TODO.md).
