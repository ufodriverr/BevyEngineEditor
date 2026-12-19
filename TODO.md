# To do

The editor's name is **BEE** (Bevy Engine Editor): the owner, 2026-11-11,
"i think we will stick to name BEE". Use it where a short name fits; what
exists (window titles, files, the repository) is renamed when they ask.

What is being worked on and what comes next. Finished items move to
[DONE.md](DONE.md); the goal is in [GOAL.md](GOAL.md).

**Next (the owner, 2026-11-11):** "i will create empyt project and u will
help me to make my 1st game using rust in our BEE." They start an empty
project from the start screen; the help is to be given as to someone who
has never written Rust (Unity terms, small steps, what to click and what
to type), and whatever the editor makes awkward on the way is the next
thing to fix. All focus is on Rust: no Rhai in what they see.

The owner's notes from that first session (2026-11-11, a new Third Person
project; their first edit, a forced jump on collecting a coin, worked):
- "Editor has to reload every time it recompiles?" and, after the answer,
  "its just that Unity doesnt have whole Editor close and reopen". The
  visible close and reopen is what they notice. Since then compiling is
  theirs to start (the Recompile button, DONE.md), and since 2026-12-19
  Recompile loads the new code into the running editor: no close and
  reopen (DONE.md, Game code reload; one restart is left, when a project
  first opens). Older ideas, not needed for this any more: keep the restart
  but hide it (the new window up before the old one goes), and the hot-patching experiment
  (step 9 of session 10) for changed function bodies.
- "What are those 2 scripts in bin folder?": hidden from the Scripts
  folder (DONE.md).
- Calling a method of another script (`force_jump` on Player from
  `collect_coin`): "its not even close to unity GetComponent(ur
  script).function". The query + `get_mut` + handing sibling components
  to the method is the unfamiliar part; the guide could show this exact
  case next to Unity's line, and the event way ("player, jump").

**The owner's build (2026-11-11, late):** `dist/BevyEngineEditor` is the
release build of `03f4845` (scripts compile on Recompile; no `bin` in the
Scripts folder; the precise package clean; a project on another drive
compiles), warmed up (its Rust sample compiled in 13 min, Play, Build Game
37 s, `cargo check` 18 s) and checked with that build on `E:`
(`t_manual_recompile.py`): a new Third Person project's first build ran by
itself and once (28 s to its own editor); a changed script and a new one
left the code `changed`; the Recompile button compiled and reloaded (22 s
with the new script, 9 s after that); a broken script failed and its fix
compiled; no `bin` in the Scripts folder; the same project name in another
folder was cleaned and built in 26 s. README.txt and TEST_CHECKLIST.txt
there describe the button.

The owner parked the work after this ("lets park it for now"). Left on
their drive `E:` for them to delete by hand: the empty folder
`E:\BEE_drive_check_before` (saferm refuses a folder next to the drive
root; the test project `after_fix` that was in it is gone, not by me) and
`E:\.claude-trash` with the test projects of these rounds (2.7 GB).

**Open after the merge of the reload pull request (2026-12-19; what was
done and checked is in DONE.md, Game code reload):**
- `dist/BevyEngineEditor` is still the build of 2026-11-11 (restart on
  Recompile). The next one is `cargo build --workspace --release
  --no-default-features`, then `tools/dist_refresh.py`, `dist_warmup.py`,
  and the manual-recompile check on `E:` again (`t_manual_recompile.py`
  expects a restart: it has to wait for `generation` to go up instead).
- A project's first open compiles its crate twice: once when the stock
  editor builds the project's editor (which no longer links the crate, but
  cargo builds the package's library with its binary), once under the
  reload's build identity. About 12 s extra for the sample. A build of the
  `editor` bin that does not need the library would remove the first.
- Build Game and the reload's builds write the project's library to the
  same file names, so each makes the other compile the crate again (it
  works, it costs one crate build each way).
- The Code Map tab is empty for scripts registered by attribute
  (`#[system]`): it reads `add_systems` calls. It was so before the merge.
- `target/debug/bevy-editor.exe` started by a double-click on Windows does
  not find `bevy_dylib-*.dll` (docs/GAME_CODE.md, Platforms). `cargo run`
  and `bevy-editor-mcp launch` do. A small launcher, or copying the DLL
  next to the exe after the build, would fix it.
- Not checked on this tree: macOS; Linux (the pull request's own checks ran
  there before the merge). The CI workflow builds and tests on Linux for
  pull requests and on demand (Actions ▸ CI ▸ Run workflow), not on a push:
  it has not run on the merged tree.
- The status bar's text for changed code still ends "the editor reloads
  with it"; with a loaded library nothing visibly reloads. Wording only.

**Still open from these two rounds:**
- `tools/api_smoke_test.py` was not run again after its change (it makes
  `assets/scripts` for its run, the sample has none now): run it at the
  next gate.
- `dist_warmup.py`'s File > Exit check answered once "the UI tree is being
  captured ... call again in a moment": the script has to ask twice, as
  `t_sweep.py --exit-only` does.

**Last full check (2026-11-11, the owner: "make sure everything properly
opens / closes / works, no missing components in demos, projects open
properly").** With `target/release` built from the pushed code, hidden:
- every demo project (sample_project with its 10 scenes and the Lamp
  prefab, the 10 games, the promo's Goblin Valley): each scene opens with
  no component kept as Missing and no warning, Play runs, Stop returns,
  File > Exit ends the editor. The 8 games that have Rust code are opened
  with their own editor (`target/release/<game>-editor.exe`); the plain
  editor shows their components as Missing by design (arena_test: 49);
- the start screen draws both pages; New Project from "Third Person
  (Rust)" compiles, opens, W walks the player, exits; the same project
  opens again; a new empty project opens, plays, exits;
- Add Component > New Rust script on an object: compiling, then the real
  component after the reload;
- `tools/api_smoke_test.py` on sample_project: 175 of 175 methods in
  each of five first runs (a freshly started editor). Run a second time
  in the same editor it passed three times of five. **Open:** twice,
  right after a full first run (with the build step), the prefab
  scenario failed in the second run (`prefab_open`: "missing 'entity'",
  an object the test looks for by name was not there); two later pairs
  of runs with tracebacks on passed, so it is a race, not chased. Once a
  scratch script could not be moved away because the editor still had it
  open: such a file is now listed as LEFT and does not fail the run.
- later the same day, after the owner's first project failed on `E:`
  (DONE.md, "A project on another drive"): New Project from the Third
  Person template on `E:`, its first build, the start-up check, a changed
  script twice, Play, File > Exit, with the fixed build.
How: the scripts were in the session's scratch folder (`t_sweep.py`,
`t_projects.py`, `t_new_rust_script.py`); what they do is described here
so they can be written again. A prefab file played by itself warns about
what its scene would give it (a HUD, the player): that is expected.
Clean-up after it: the test projects under `target/mine`, the film
folder's test clips and check pictures, the session files the sweep
changed in `games/*/.editor` (set aside in `git stash`, entry "sweep
2026-11-11", never applied: it can be dropped).

## Next, after everything in "In progress" is finished, committed and compiled

**A new promo video: made (2026-11-11), waiting for the owner's verdict.** (owner, 2026-11-10, while session 10 was still
running: "add it to ToDo and make it AFTER all what u been doing before is
finished/commited/compiled"). Not started. The owner's brief, in their words:

> Make new Promo video, but this time focus on making sure that each video
> sequence actually properly shows all features, when u demonstrate
> Shadergraph, make sure to SHOW with some zoom ins/out on how u connect
> Elements and final result, maybe build Holo shader from empty shader graph,
> same goes for Spline, show spline, and show some to use it, same goes for
> animations, and animator and all OTHER amazing features u made in this
> Engine. GOAL: Demonstrate Engine u created in best possible way, u have
> blender to make some nice models, u can grab some free texture OR generate
> them using GPT or something, but ull need to tile them i think if its for
> Terrain example and so on, maybe make some nice Forest and demonstrate.
> Remember, u showing the WORLD ur amazing Editor for this amazing Engine.
> Maybe make some nice scene and walk around in it using 3rd person
> controller and so on u know. U can take 1 of models we already have in
> …\AI_Made_Things\GameIdeas\concepts\ConceptsTurningReal\09-goblin-chain-gang
> like Boss to demonstrate animation and other stuff. if needed start a loop.

What that asks for, as a checklist:
- Every sequence shows its feature being used, step by step, not only the
  result. Zoom in on the detail (connecting nodes) and out to the result.
- Shader Graph: start from an empty graph and build a hologram shader on
  camera, then show it on an object.
- Splines: draw one, then show a use for it (a path, a fence, a road).
- Animation: clips, the Animator graph and its states on a real character
  (the goblin boss model from the folder above is offered).
- Terrain and a forest: tiling textures (free ones, or generated), models
  made in Blender, scattering.
- A walk through the finished scene with the third-person controller.
- Rust scripting belongs in it too (it did not exist for the first video):
  save a script, the editor reloads, the change plays.
- The other features, each with a moment where it is clearly used.
- Tools the owner named: Blender for models, image generation or free
  textures (tileable for terrain), the editor's own Recorder
  (`editor.record`). Work hidden as always; a loop is allowed if it helps.

**Plan (2026-11-11; started when session 10's work was pushed).**

What the first video was (`…\Claude_Prompt_Projects\Films\0005_BevyEngineEditor_Promo`:
`00_beats.md`, `05_clips`, `06_edit`, `scripts`): 16 sections of 8 to 16 s
on a 120 BPM grid, footage from `editor.record` driven through the API with
a drawn cursor, lower-third captions, one ElevenLabs music track, no voice.
Each feature was on screen too briefly to see how it works: that is what
the second one fixes.

Open questions for the owner (asked 2026-11-11, not blocking the scene
work): use `/film-making` for it or keep it as editor capture cut with
ffmpeg; music (Suno) and a voice-over (ElevenLabs), which spend credits.

Idea: one world, built on camera from an empty project, then walked
through. Working title "Goblin Valley": a forest valley with a mine, the
goblin Boss as the player. Each section starts from nothing, builds the
thing step by step with zoom-ins on the detail, and ends on the result in
the world. Sections are 15 to 30 s, the whole video 3 to 4 minutes.

| # | Section | Built on camera (zoom on) | Result shot |
|---|---|---|---|
| 0 | Title | | the finished valley |
| 1 | Start screen | New Project from the hub | the empty scene |
| 2 | Terrain | raise hills, cut a valley, paint grass / rock / path (the brush, the layer list) | the valley from above |
| 3 | Forest | scatter trees, rocks, grass with the brush (density, the scatter settings) | a fly-through |
| 4 | Sky and light | time of day from noon to dusk, fog (the Environment card) | god's-eye to ground |
| 5 | Modeling | a wooden platform with ProBuilder: extrude, bevel, a boolean door (the face being pulled) | the mine entrance |
| 6 | Splines | draw the rail path knot by knot, rails along it, a cart following it (the knots and tangents) | the cart rolling into the mine |
| 7 | Shader Graph | an empty graph, then node by node: fresnel, scan lines, scrolling time, colour, alpha (each wire) | hologram ore crystals |
| 8 | Characters | drop the Boss FBX in, its clips, the Animator graph: idle / walk / run blend, an attack trigger (the transitions) | the Boss in the Game view |
| 9 | Scripts are Rust | Create Rust Script, the code, save, "Compiling", reload, the change plays (status bar, the code) | a pick-up counted on the HUD |
| 10 | Physics | the ball and chain: joints, a throw into crates (the debugger's casts) | crates flying |
| 11 | Particles | torch fire and fireflies from a new emitter (modules switched on one by one) | the mine at night |
| 12 | NavMesh | bake, agents and their paths (the baked mesh) | grunts walking to the mine |
| 13 | Game UI | a canvas: a bar, a button wired to a Rust function | the HUD in play |
| 14 | Prefabs | an ore node as a prefab, an override, a variant | three kinds of ore |
| 15 | The walk | | the Boss runs through the forest to the mine, day to night |
| 16 | For AI too | API calls building a camp while the calls scroll | the camp |
| 17 | Build | Build Game, the report | the game running by itself |
| 18 | End card | | |

Assets:
- The Boss: `…\AI_Made_Things\GameIdeas\concepts\ConceptsTurningReal\09-goblin-chain-gang\3dModels\characters\char_boss\export\char_boss.fbx`
  (88 bones; takes idle, walk, run, carry_goblin, pan_swing, throw,
  whip_crack; texture inside; `clips.json` has loops and events; 1 unit
  tall, game size 1.4 m). The same folder tree has a grunt, two wolves,
  the pan, the ball and chain, a whip, a mine entrance and ore nodes
  (check each for an exported FBX before using it).
- Trees, rocks, grass, rails, the cart, crates: modelled in Blender
  (headless, `C:/Program Files/Blender Foundation/Blender 5.2/blender.exe`).
- Terrain textures (grass, rock, dirt path): generated with the Codex CLI
  (the owner's ChatGPT subscription, as their notes route images), made
  tileable, checked by tiling 3x3 before use.

How it is recorded: the showcase project runs in a hidden editor that is
NOT the owner's build (`target/release/bevy-editor.exe`, the repository's
engine; never `dist/BevyEngineEditor` while they test), driven through
the API with synthetic input. Record larger than the final frame so
zoom-ins are cuts into real pixels, not upscales (check what size a
hidden window can have). One script per section, re-runnable, each ending
with a contact sheet that is checked for the section's "built on camera"
steps before it counts as done.

Order of work: (1) the showcase project and its assets, section by
section, fixing what the editor gets wrong on the way (each fix with a
test; gate before a build); (2) the section scripts and recordings; (3)
the edit, when the owner has answered the two questions. Progress goes in
this list.

Where things are: the film's folder is
`…\Claude_Prompt_Projects\Films\0006_BevyEngineEditor_Promo2`
(`project/` = the showcase project "Goblin Valley", made with
`--new-project`; `assets_src/` = Blender scripts, raw textures, previews;
`scripts/`; `05_clips/`). The first video's `scripts/director.py` in 0005
has the helpers to reuse (API calls, paced typing, clicks, camera orbits,
record start / stop). Start the showcase editor hidden with
`target/release/bevy-editor.exe --hidden --port 15799 --project <project>`.

- [x] The Boss imports (2026-11-11): `models/boss/char_boss.fbx` in the
      project, textured, humanoid avatar found, all seven clips listed
      (`Boss_Rig|idle` ...). One warning: 183 vertices had more than 4
      bone weights. Its Animator controller is written and loads without
      problems: `animators/boss.animator.ron` (Speed: a 1D blend idle 0 /
      walk 0.7 / run 1.82; triggers PanSwing, Throw, WhipCrack from Any
      State, back at 90% of the clip); scene `scenes/boss_setup`. The
      model is 1 unit tall: set its import Scale Factor to 1.4.
- [x] Recording size (2026-11-11): `editor.record {window_size}` works
      hidden at 2560x1440 and 3840x2160 (about 26 new frames a second at
      both; 0 dropped at 4K). For zoom-ins the UI has to draw at double
      scale in a 4K window (the layout of 1080p, twice the pixels): the
      editor had no UI scale setting: `editor.record {ui_scale: 2}` is
      written (`editor/src/recorder.rs`, the window's scale factor
      override), gate running; then rebuild, regenerate the method table
      (`bevy-editor-mcp docs`) if its test asks, and try a 4K clip.
      While cargo builds, the showcase editor runs from a copy:
      `target/mine/promo_bin/bevy-editor.exe`.
- [x] Terrain textures (2026-11-11, an agent, 12 Codex image calls):
      grass, forest_floor, dirt_path, rock_cliff, gravel_mine, sand, each
      with a normal map, in `project/assets/textures/terrain/`; made
      tileable with a second generation patched over the seams
      (`assets_src/textures/make_tiles.py`, checks in
      `assets_src/textures/check/`). Weakest: rock_cliff (its strata
      repeat by rows).
- [x] Blender models (2026-11-11, an agent): 17 nature models, 16 props
      and three converted goblin-project models in
      `project/assets/models/`; lineups in
      `assets_src/previews/_lineup_*.png`, sizes and triangle counts in
      `_report.json`; `python assets_src/blender/build_all.py` rebuilds
      all (1 minute). Vertex colours, no textures, UVs everywhere. To
      know when placing them: `rail_segment` runs z 0 to -2 with the
      rail top at y 0.215 (the cart's origin is its wheel contact: put
      it at that height); `minecart` has nodes Body, Wheels_Front,
      Wheels_Back (turn the wheel pairs about local X); `mine_entrance`
      faces -Z, opening 3 x 3 m, its sign board has its own material
      SignBoard; ore crystals have materials Crystal and Rock, the
      crystals' UV v runs foot to tip (for the hologram's scan lines);
      `wooden_platform`'s ramp runs toward -Z. Goblin project:
      `goblin/creature_wolf.glb` (skinned, clips bite, death, growl,
      hit, howl, idle, run, sit_scratch, sleep, walk; scaled 1.4),
      `tool_pan.glb`, `tool_ball_and_chain.glb` (hand-prop pivots). Its
      mine entrance and ore nodes were raw zips only, not used. Weaker:
      oak canopies are smooth "cloud" blobs, the fern is generic, rocks
      are a plain grey.
- [ ] The valley: terrain, forest, sky. Terrain done as a first pass
      (2026-11-11): `scripts/world.py terrain` in the film folder builds
      scene `scenes/valley` (160 m, valley floor at 3 m, ridges 16 to
      26 m, a 34 m cliff for the mine at (0, -50), the path and the yard
      painted; flat-colour placeholder layers until the textures are
      there: it uses `textures/terrain/*.png` by itself once all four
      exist). `world.py look` measures heights and takes pictures into
      `assets_src/check/`. The film's `scripts/ed.py` is the API client,
      `start_editor.py` starts / stops the hidden showcase editor, and
      `apihelp.py <method>` in the session scratchpad prints a method's
      help (editor.help returns all 200 at once).
      Forest (2026-11-11): `world.py forest` scatters 350 trees, 87
      rocks, 265 bushes / ferns / stumps and 832 grass tufts and flowers,
      keeping the path, the yard, the mine front and the start clear.
      Still to do here: sky and light, trees on the steeper slopes (the
      slope limit leaves bare bands), a larger tile for forest_floor
      (it shimmers far away).
- [x] Mine entrance, rails on a spline, cart (2026-11-11): `world.py
      mine` places cliff pieces around a timber portal with a dark
      tunnel, ore crystals, torch stands, the "Rails" spline (42 m, a
      SplineInstantiate of `rail_segment.glb` every 2 m), the Minecart
      with a SplineAnimate on it (ping-pong, 14 s), the loading yard
      (platform, crates, barrels, fence), a camp at the start and
      torches along the path. `world.py views` takes the pictures. To
      refine: the top cliff piece floats, the terrain's stretched rock
      shows behind the portal.
- [x] Hologram shader graph, ore crystals (2026-11-11): `world.py shader`
      builds `shaders/hologram.shadergraph.ron` through
      `editor.shadergraph_edit` (19 nodes: world position y x Lines + Time
      x Speed, Fraction, Smoothstep for the scan lines; Fresnel for the
      rim; Glow Color; transparent, two-sided). A ShaderMaterial on a
      model's root covers every mesh of the model, so each ore node is an
      empty with two models under it, `ore_crystal_X_rock.glb` and
      `ore_crystal_X_gems.glb` (made by
      `assets_src/blender/split_crystals.py`), and only Gems has the
      shader.
- [x] The whole world rebuilds from one command (2026-11-11):
      `python world.py terrain forest shader mine boss fx` (about 6
      minutes; every stage can be run again by itself, but `terrain`
      starts a new scene, so the others follow it). Pictures of the
      result: `assets_src/check/mine_front.png`, `play_run.png`,
      `valley_eye_level.png`, `view_yard.png`, `dusk_valley.png`.
      Verified in it after the terrain fix: a dropped box, capsule and
      ball rest on the ground; Play at 75 FPS with the ore sensors (the
      status bar shows 20 FPS in a hidden window: that is the unfocused
      window's own limit, the Recorder runs it at full speed).
      Editor problems met on the way: a Shader Graph file deleted and
      created again under the same path was still the old graph in
      memory (`shadergraph_edit` said "a node 'pos' exists already":
      fixed 2026-11-11, DONE.md). Not fixed yet: `editor.help` ignores
      its `method` argument and returns every method; the profiler's FPS right after opening a scene still
      averages the loading frames.
- [x] Rust scripts for the Boss (2026-11-11): the showcase project is a
      Rust project (package `goblin_valley`; its first build compiled the
      engine's crates for the repository's project graph in 13 min).
      `src/boss.rs` (camera-relative walk, sprint, jump; Animator Speed,
      triggers on left mouse / Q / E), `src/ore.rs` (TriggerEnter pick-up),
      `src/game.rs` (HUD count, R restarts), `src/day_night.rs` (turn the
      sun). `world.py boss` makes the Third Person Player with the Boss
      model (scale 1.4, yaw 180) and its Animator as a child, Ore on the
      five crystals, Game / Score / Help. Played with synthetic keys: he
      walks down the path with the walk clip blended in, HUD "Ore: 0 / 5".
      `world.py fx`: `particle_torch` and a warm point light on the ten
      torch stands, `particle_fire` on the campfire.
      Found on the way and fixed in the engine: dynamic boxes and capsules
      fell through terrains, and sensor spheres near a terrain cost
      milliseconds per step (DONE.md, physics). The showcase editor has to
      be rebuilt against that fix before the pick-ups are measured again.
- [x] Physics, particles, prefabs as short shots (2026-11-11, see the recordings below); NavMesh and a canvas UI are not in. Particles are
      in (torches, campfire). Still to place: a physics corner (the ball
      and chain, crates to knock over), wolves or grunts on a baked
      NavMesh (`goblin/creature_wolf.glb` has walk / run / idle clips), a
      canvas UI, an ore prefab with a variant.
- [x] Section scripts and recordings (2026-11-11; what is in and what is not is listed below). The owner's answer to
      the open questions (2026-11-11): none wanted, "i told u what to do":
      decide and carry on. Decided: editor capture cut by our own
      compositor, captions and no voice, the first video's music track
      (200 s, `0005.../04_audio/music.mp3`) unless they ask for a new one.
      How a section is recorded (film folder, `scripts/`):
      - `layouts.py <name>` writes a dock layout into the project's
        `.editor/session.ron` and restarts the hidden editor at 3840x2160
        with the UI at double scale (layouts: graphwide, tools, scatter,
        full, view ...).
      - `film.py`: paced synthetic input (`click`, `menu`, `drag`,
        `type_slowly`, `key`, a cursor that glides), camera moves
        (`orbit`, `fly`), `record_start` / `record_stop`, and `mark(label,
        rect)`: each step notes its time and where on screen it happens,
        saved as `05_clips/<clip>.marks.json` for the edit's zooms.
      - `sec_<name>.py record` records one section and makes
        `05_clips/<clip>.sheet.jpg` (16 frames) to check it.
      - `compose.py`: shots (clip, in, out, speed), zoom keyframes eased
        between marks, a lower-third caption and step notes, rendered
        frame by frame to 1080p.
      Everything on camera is real input in the real window (menus,
      brush strokes, wires dragged port to port, typed values), shown by
      a drawn cursor. That cursor did not exist (the API help promised
      it): `synthetic_input::draw_cursor` now paints an arrow, a disc
      while a button is down and a ring from each press, only while the
      Recorder records (test `the_drawn_cursor_follows_presses`; NOT
      gated or committed yet: run the gate before the next commit).
      Recorded (05_clips, each with marks and a contact sheet):
      `02_terrain` (terrain from the menu, hills raised with the brush,
      smoothed, rock and a path painted), `03_forest` (the Scatter Brush:
      trees, undergrowth, a meadow, Shift erases), `06_spline` (Draw
      Spline, six knots clicked on the ground, Add Component
      SplineInstantiate, the rail model dragged from the Assets panel
      onto Source, a cart dropped in with a SplineAnimate, Play),
      `07_shader` (the hologram from a new graph: 12 nodes by
      right-click + search, 13 wires dragged, values typed, Transparent +
      Two Sided), `08_animator` (the Boss FBX dropped into the scene, its
      clips, states made by dragging clips onto the Animator, Make
      Transition, Preview with the blend tree's Speed and the triggers),
      `09a_script` / `09b_script` (Create > Rust Script, the code typed
      in the Code tab, save, compiling; then the component added to the
      five ore gems and Play).
      Clean shots through the game camera at 1440p (`sec_shots.py`, the
      project's `src/film_camera.rs`: a FilmShot component flies the
      Main Camera in Play mode): `00_title`, `03r_forest`,
      `07r_crystals`, `06r_cart`, `04r_dusk` (the sun turned down by the
      API during the shot), and the game itself: `15a_walk` (W, Shift),
      `15b_action` (jump, pan, whip, throw), `15c_ore` (two ore picked
      up, the HUD counts).
      The valley scene now has Spin (the script written on camera) on
      the five ore gems, saved.
      The other features as short shots (`sec_more.py`, layout "full",
      set up through the API and shown in the editor): `05_modeling` (a
      tower by inset / extrude, a doorway by a boolean), `10_physics` (a
      wall of 20 crates and a 60 kg ball with an initial velocity),
      `11_particles` (Firework and Magic Swirl from GameObject > Effects
      > Particle Presets, at dusk), `14_prefabs` (an ore node as a
      prefab, three instances, Prefab Mode: the change reaches all),
      `16_api` (a stone ring and a spiral of steps, 48 spawn calls).
      Not in the film: the start screen (the hub cannot be driven in a
      hidden run), NavMesh agents (no quick way found to give an agent a
      destination without a script; the wolves are not in), a canvas UI
      built on camera (the menu-made controls all land in the middle of
      the panel and need placing; the game's HUD is in the walk), Build
      Game (it would open the built game's window on the owner's screen).
      Editor problems the recordings found. Fixed (gate before the
      commit): no drawn cursor in recordings; a spline knot or a line
      point clicked on a terrain landed on the plane y = 0 under it
      (`scene_tools::surface_under`, click-picking's filter); a model
      dragged into the Scene view landed on y = 0 as well
      (`project_ops::drop_point`: the surface under the cursor first).
      Fixed later the same day on the owner's word ("should be maybe
      split into 2? New Script Rust/New Script rhai"): Add Component's
      `New script "X"` made a Rhai script even in a Rust project; it is
      two entries now, Rust first (DONE.md).
      Not fixed: the Add Component search keeps the last text; with Auto Recompile off a
      manual recompile after files changed outside the editor needed a
      second one before the new component showed; the Physics Debugger's
      Show Colliders stays on between sessions (it was mine, left on).
      Learned: a wire dropped on empty canvas opens Create Node and wires
      the new node's first fitting input; a submenu needs the cursor to
      go sideways first (`film.menu`); node values are typed in Node
      Settings (the fields on a node are only widgets at zoom 0.8 and
      up); an engine source edit makes the running project editor
      rebuild itself (about 5 min) and restart with a new scene.
- [x] The edit (2026-11-11): `06_edit/promo2.mp4` (4 min 11 s, 1080p30,
      245 MB) and `promo2_web.mp4` (the same, smaller), `chapters.txt`,
      `promo2.sheet.jpg`. For the owner to watch and judge; what they
      want changed is the next step. `scripts/cut.py`: one function per section returns its
      shots (stretch of a clip, speed, zoom keyframes from the marks,
      caption, step notes); `python cut.py list` prints the lengths,
      `python cut.py <section>` renders one section, `python cut.py`
      the film to `06_edit/promo2.mp4` with the music (the first video's
      track, its 60..120 s played twice on a bar line when the film is
      longer than the track) and `chapters.txt`. Second cut (2026-11-11):
      251 s: title 10, terrain 23, forest 19, splines 27, Shader Graph
      40, characters 33, Rust scripts 27, more features 33 (modeling,
      physics, particles, prefabs, API), lighting 8, the walk 23, end 8.
      A render takes about 20 minutes (4K decoding). Check the contact
      sheet (`promo2.sheet.jpg`) after every render.

## In progress

**Session 10: scripting in Rust** (owner, 2026-11-10, quoted in GOAL.md;
branch `rust-scripting`, pushed to origin on the owner's word). Rust is the
way to write game code. Rhai stays as an optional extra (owner, 2026-11-10:
"If we can maintain it then i mean why not, its might be cool addition.,
but primary will be Rust ofc."): keep it working while that is cheap, build
nothing for Rhai only.

The owner has never written Rust ("this is going to be as close to real
1st time user as u get"): their manual review is the first-time-user test.
Beginner mistakes must be tried before a build is handed over.

**Where it stands (read this first after a break).** Built, merged, gated
and in the owner's build: see DONE.md, "Scripting in Rust". Last gate
(2026-11-11): `RUST_TEST_THREADS=2 cargo test --workspace --release
--no-fail-fast`, 997 passed, 0 failed, 30 ignored. The branch
`rust-scripting` is on origin (the owner said to push; not merged into
`master`).

Rules learned this session:
- cargo only with `--workspace` here. `cargo test -p editor_runtime` started
  a full Bevy rebuild (another feature set); narrow with the test-name
  filter after `--` instead.
- No engine source edits while a gate or a build runs (it compiles a mix),
  and stop every test editor first (`rs_loop.py stop` matches `--hidden
  --port 15799`).
- Scripts that hold backslashes or Rust raw strings go through the Write
  tool, not a heredoc.

A dist refresh, every time (else the owner's first build compiles the
changed engine crates for minutes): `cargo build --workspace --release`;
`python tools/dist_refresh.py` (the four exes, the engine snapshot, the
Rust sample, the templates, the guide); start the
dist's `bevy-editor.exe` hidden on `dist/BevyEngineEditor/rust_sample`
(`rs_loop.py start`), wait until `editor.game_code` says `up_to_date` with
`loaded: true` (`wait_loaded.py`; about 13 min when runtime changed, 56 min
from nothing); `editor.build` there (warms the shipping link, 33 s); stop
the editor; `cargo check --workspace --all-targets` in `rust_sample` (warms
rust-analyzer's build, 4 min 45 s from nothing). (The build folder has no
`sample_project` any more: the owner had the old Rhai sample removed on
2026-11-11. A project the owner made themselves is never overwritten.)

The owner's first look (2026-11-10, late) asked for three things, all done
(DONE.md): a project picker at start with a way to make a new project; a
Rust demo ("simple 3rd person walk around coins collect with jump"); a
clean-up of the repository's folders.

The owner's build (`dist/BevyEngineEditor`) was refreshed on 2026-11-11
in the afternoon from commit a52e0b0 (everything in DONE.md up to the two
New script entries), with the warm-up: its Rust sample compiled against
the new engine snapshot (17 min), opens with nothing Missing, plays,
Build Game works (40 s), `cargo check` in the sample is warm. The refusal
earlier that day was Claude Code's automatic permission check, not a
rule of the owner's ("i never set any RULES that u cant override
build"): the refresh is the last step of gated work, no question needed.

What is left, in order:
1. The owner's test of the build (`dist/BevyEngineEditor/TEST_CHECKLIST.txt`,
   part 0 (start screen and the demo), parts A to D and B2 "mistakes").
   Their notes come first.
1a. The start screen, not done yet:
   - It was only seen as hidden screenshots: clicking through it (rows,
     the folder picker, Create) needs the owner or a way to send it
     synthetic input (it has no API).
   - File > Open Project... in a `--hidden` run starts a hidden hub nobody
     can click (it has to be ended by hand). Refuse it there.
   - More templates when the owner says what "default" should have (their
     words: "im not sure what we should call default yet").
   - README.md's quick start still says `cargo run -p editor_app`: with
     `-p` cargo rebuilds Bevy with another feature set here. Say
     `cargo build --workspace --release` and the exe instead.
1b. Still unguarded, found while testing beginner mistakes:
   - A panic outside the attribute functions ends the editor: the project's
     `plugin` function, systems it adds by hand, engine code. When that
     happens at every start, the launcher hands over to the same crashing
     editor again. Wanted: the crash hook of a project's editor marks its
     build record (`crashed: message`), the launcher then opens the project
     in the stock editor, which shows the message and builds only when a
     code file changes.
   - Bevy's default error handler panics (a command on a despawned entity
     from an unguarded system). In the editor it should log an error.
   - `.vscode/extensions.json` recommending rust-analyzer in new projects
     (`project_code::create`), so VS Code offers to install it.
2. Not seen live yet: reload-on-focus with a focused window (needs the
   owner; hidden runs reload at once), `--no-game-code`, a file saved
   during Play compiling at Stop, opening VS Code / Cursor (never triggered
   on purpose), rust-analyzer on a project, "right-click > Add to lib.rs".
3. Next API round, from `docs/SAMPLE_RUST_PORT_NOTES.md` "Still clumsy":
   `SceneObjects::get(&query, name)`; a `UiTexts` parameter (set a UI text
   by object name, like `Hud`); `#[ui_callback(Component)]` (a callback
   that gets the target's component, as a UnityEvent calls a method of a
   script); an `AnimatorStateEntered` entity event; a `Clips` parameter
   and an `AnimationEvent` entity event for property clips; `OnDestroy` /
   `OnEnable` rows for the guide's Unity table.
4. A project's editor that sees the engine change under it only says so
   (`ENGINE_CHANGED` in `editor/src/game_build.rs`). It could rebuild in
   place: a loaded DLL can be renamed on Windows, so move
   `engine_dylib.dll` / `engine_bevy.dll` aside, drop the build record (so
   the launcher never pairs an old exe with new DLLs), build, restart.
5. Hot-patching experiment (step 9 below), last.
Measured on this machine (2026-11-10, release build, 2 cargo jobs):
- One changed file in `games/arena_test` (3.5k lines): 44.6 s. Of that
  ~35 s is compiling the game crate at opt-level 3 without incremental and
  ~10 s is linking the 185 MB static editor exe. A no-op build is 1 s.
- The editor starts in 1.6 s (process start to the API answering).
- The whole engine links as ONE Windows DLL (`crates/engine_dylib`,
  217 MB): 59,326 exports, 90% of the PE limit of 65,535. Too close: split
  it in two (Bevy / the rest).
- Bevy 0.19.1 has `hotpatching` (Dioxus subsecond; run under
  `dx serve --hot-patch`; patches function bodies of the binary's own
  crate only; experimental, Windows linker problems reported).

Design (decided, keep unless a test disproves it):
- A project IS a normal Bevy cargo package: `Cargo.toml`, `src/lib.rs`
  (`pub fn plugin(app)`), `src/bin/editor.rs` and `src/bin/player.rs`
  (three lines each), `assets/`, `project.ron`. Scripts are modules under
  `src/`. rust-analyzer works when the folder is opened in VS Code.
- `crates/engine`: one dependency for game code (`use engine::prelude::*`:
  Bevy's prelude, the engine's components, `#[system(Update)]`,
  `run_editor!` / `run_player!`). The project also lists `bevy` itself
  (Bevy's derives need it) with no extra features.
- `#[system(Schedule)]` registers a system by itself (`inventory`, as
  Bevy's `reflect_auto_register` does for types); `plugin()` in lib.rs
  stays for ordering, sets, states, resources.
- Reload = recompile + restart (Unity's domain reload): the scene's unsaved
  changes, camera, window and API port come back (already built). A Bevy
  plugin can't be unloaded from a running `App` (component ids, schedules,
  type names point into the old code), so no in-process swap.
- Speed, in order: (1) game crate at opt-level 1 + incremental, deps at 3;
  (2) the engine as DLLs, so a script change links only the game's code;
  (3) hot-patching of function bodies while playing (experiment, last).
- Out-of-tree projects build with `--release` into the engine's build dir,
  so Bevy's compiled crates are reused (registry crates hash the same from
  any workspace when features, lock versions and profile match; engine path
  crates hash by absolute path, so they are shared by all projects but
  separate from in-tree builds). The project's own crate is the exception
  through `[profile.release.package.<name>]` (opt 1, incremental, debug,
  checks). NOT `[profile.release]` + `package."*"`: tried 2026-11-10, it
  gives build scripts and proc macros opt-level 3, which changes every
  crate's hash and recompiles all of Bevy (0.75 GB of such leftovers sit in
  `target-physics/release` until its next purge).
- Feature sets must match the engine workspace's for that reuse: checked
  with the scratchpad's `compare_features.py` (0 differences after
  `engine` took `rand` with default features, as the games do). Re-check
  when a crate's dependencies change.
- `engine_bevy` / `engine_dylib` are excluded from the workspace: as
  members cargo builds them without `-C prefer-dynamic`, each gets its own
  copy of std and the second fails to link ("std only shows up once").
- Scripted edits: Python here defaults to cp1251. Always
  `encoding="utf-8"` and write bytes (a failed text write emptied
  game_build.rs once).
- One project per package name in the shared build dir (two projects with
  the same root package name would be taken for each other): the editor
  keeps a name → folder list in the build dir and cleans that package when
  the folder changes.
- The engine a project builds against is a folder (`engine/` next to the
  editor exe: a snapshot of `crates/`, `vendor/`, `Cargo.lock`; else this
  repo). `dist` gets the snapshot and its own build cache, so the owner's
  projects never compile the lead's half-done engine edits or wait for a
  gate build's lock.
- The stock `bevy-editor.exe` is the launcher: a project with a
  `Cargo.toml` and a built editor → it starts that one at once; not built
  → it opens without the game's code (its components show as Missing),
  builds in the background, restarts into it. A project's own editor
  checks its code on start and on every change under `src/` (auto
  recompile, like Unity), never while playing.
- vendored bevy-inspector-egui becomes a plain path dependency (a
  `[patch]` only works in the root manifest, which a project's would be).
- Compile on save, reload on focus: cargo starts when a code file changes,
  but the restart into the new binary waits until the editor's window has
  the focus (state `Compiled`), so it never takes the keyboard from VS
  Code. `--background` / `--hidden` runs restart at once.

Checked live 2026-11-10 with the out-of-tree test project
`target/mine/projects/hello_rust` (hidden editor, port 15799):
- First build of a project: 13 min 22 s, all of it the engine's own
  crates for the out-of-tree identity (Bevy reused); once per engine
  folder, shared by every project after that.
- `engine_bevy.dll` 41,185 exports (62% of the limit), `engine_dylib.dll`
  16,708 (25%). The project's `editor.exe` is 0.5 MB. cargo puts both DLLs
  next to it in `<project>/target/release`; only Rust's std DLL needs the
  path (`rustc --print target-libdir`, NOT `<sysroot>/bin`).
- One changed script: cargo 3.2 s (was 44.6 s); a no-op check 1.0 s.
- The DLL-linked editor starts in 1.65 s; `Spinner` (reflect
  auto-registration across the DLLs) is in Add Component with its default
  and doc comment, `#[system(Update)]` runs in Play, Stop restores.
- `--hidden` renders and `editor.screenshot` works with no window shown.
- The whole loop, timed by `rs_loop.py edit` (scratchpad): save a script
  → 0.3 s the editor notices → cargo 4.6 s → old editor gone at 5.1 s →
  the new editor answers with the new code at **6.4 s** (default value
  changed from 0.25 to 0.5 confirmed through `editor.component_types`).
- A compile error: `failed` after 3.1 s, `editor.code_errors` has rustc's
  message with the absolute file, line and column, Play is refused with
  the reason; the fix compiles and reloads by itself.

Steps:
1. ☑ Two DLLs instead of one; a game exe linked against them runs
   (reflection auto-registration, the editor UI); the compile + link time
   of one changed file measured (above).
2. ◐ `crates/engine` + `crates/engine_macros` (`#[system]`): work live;
   their tests and the in-tree gate not run yet.
3. ◐ Project code scaffolding in `editor_runtime::project_code` (written,
   unit tests not run yet): detect, generate Cargo.toml / lib.rs / bins /
   `.cargo/config.toml` / `.vscode` / `.gitignore`, script template, `mod`
   lines, engine path, lock and Bevy version following the engine.
4. ◐ `game_build.rs`: one `CodeState` (NoCode / UpToDate / Changed /
   Compiling / Checking / Compiled / Failed). Live: auto recompile on
   change, restart, error path, Play refused. Not yet live: the stock
   editor's hand-off and first build, `editor.create_script` on a project
   without code, reload-on-focus with a real focused window (only the
   background path ran), Checking (written after the test).
5. ◐ UI, written by two agents and merged (6218f3f), not compiled yet:
   Scripts root in the Assets panel, Create ▸ Rust Script, compile state
   in the status bar, Console error → external editor, Edit ▸ Preferences
   (External Script Editor, Auto Recompile), Assets ▸ Open Rust Project,
   the script button on a component card, a dropped `.rs` adds its
   component, `editor.scripts`, `editor.preferences`. Their "check live"
   lists are in the session notes below.
6. ☐ The sample project's Rhai scripts ported to Rust (same behaviour),
   gaps listed and fixed.
7. ☐ docs/RUST_SCRIPTING.md (with a Unity → Rust table), GAME_CODE.md,
   api_spec, smoke tests.
8. ☐ dist: engine snapshot + build cache + the sample project with code.
9. ☐ Hot-patching experiment (`dx`), reported with numbers either way.
   Research done 2026-11-10 (read from dx 0.7.10's source and issues,
   nothing run). Bevy 0.19.1 resolves to subsecond / dioxus-devtools
   0.7.10, so the CLI is dx 0.7.10 (prebuilt zip on the Dioxus GitHub
   release v0.7.10). Blockers for our layout, all with workarounds:
   - a package with lib + bin gets an EMPTY patch that still reports
     success (dioxus #5778, open): the scripts must be modules of the bin
     crate (`#[path = "../lib.rs"] mod game;` in editor.rs) or a separate
     workspace-member lib the bin depends on directly;
   - `linker = "rust-lld.exe"` breaks dx's link (#4694): use the
     toolchain's `gcc-ld\lld-link.exe` or no linker setting for dx runs;
   - dx has no `build-dir` support and builds in its own profile and
     `--target` folder: Bevy and the engine compile again once (~30 min),
     with target and build dir inside the project;
   - Windows needs `LIB` (run from vcvars64, #4911); Bevy 0.19 + dx
     crashes under Vulkan (#25384): `WGPU_BACKEND=dx12`;
   - dx ignores DLLs: patches against symbols of our engine DLLs may not
     link; untested, fallback is the static engine (another full build);
   - dx copies the exe under `target/dx/...` and launches it itself
     (args via `--args`), so `current_exe()`-based logic sees that folder;
     the editor's own auto recompile must be off while dx serves.
   What a patch can do: bodies of existing systems / observers. New
   systems, changed parameters, struct layout changes and new `#[system]`
   functions need the normal recompile + restart. So it can only ever be
   an extra fast path on top of the restart loop, never replace it.
   Estimate: a day of trial and error; do it after everything else works.
10. ◐ Engine upgrades: a project's `Cargo.lock` and its `bevy = "=x"` line
   follow the engine's. Written in `sync_machine_files` (stamp
   `.editor/engine_lock`: when the engine's lock changed since the project
   last took it, it replaces the project's lock and the bevy version line
   is fixed; cargo resolves the project's own extra dependencies again).
   Its unit test has not run yet; a gentler merge that keeps the project's
   own pins is possible later.
11. ☐ VS Code: `.vscode/launch.json` (debug the project's editor with the
   library folders on PATH), and warm rust-analyzer's `cargo check` build
   in the dist cache.

Agents running (worktrees from c1e227b, no cargo; the lead merges and
compiles): (1) Scripts root in the Assets panel, Create ▸ Rust Script, drop
a script on an object, the Inspector's Script row, `editor.scripts`;
(2) compile indicator in the status bar, Play button, Console → external
editor, `external_editor.rs`, Edit ▸ Preferences, Assets ▸ Open Rust
Project, `editor.preferences`; (3) the sample project's 12 Rhai scripts as
Rust scripts + `docs/SAMPLE_RUST_PORT_NOTES.md` (the gap list).
Still to brief: docs/RUST_SCRIPTING.md once the timings are measured.
Agent (3) is merged too (6a80fba): `sample_project` is a project with
code, 12 scripts in `sample_project/src`, never compiled yet. Its gap list
(`docs/SAMPLE_RUST_PORT_NOTES.md`, 15 items) is the Rust scripting API
work. Three more agents run on it since 2026-11-10 (worktrees, no cargo):
- G1 runtime: `Added<T>` right on every Play (Unity's Start), `PlayTime`,
  `SceneObjects` (find / find_all / child), object references in
  components, `SceneSwitch::reload` / `load_index`;
- G2 physics: `CollisionEnter` / `CollisionExit` / `TriggerEnter` /
  `TriggerExit` entity events (one source shared with Rhai), a
  physics-ready signal, forces from a normal system, `GameScreen`
  (mouse ray, world to screen);
- G3 gameplay / UI: `Animators` + a public Animator system set, typed UI
  events and `#[ui_callback]` (listed in the Inspector's function picker),
  `play_sound`, `Mixer`, fullscreen request, input helpers.
G2 is done, not merged yet (e334782 on
`worktree-agent-a8e6f9c9caf54e5ff`; merge when no build is running). What
it gives scripts (all in `engine::prelude`): entity events / messages
`CollisionEnter`, `CollisionExit`, `TriggerEnter`, `TriggerExit`
`{ entity, collider, other, other_collider }` delivered to the body's
object and to a child collider's own object (Rhai now reads the same
`Contact` messages, one derivation in `crates/physics/src/contacts.rs`);
`PhysicsReady` (message + global event) and the run condition
`physics_ready`; `commands.entity(e).push_body(BodyPush::impulse(v))`
(`BodyCommandsExt`; also `force` / `velocity_change` / `torque` /
`at_position` / `explosion`, `.relative()`), avian's `Forces`,
`LinearVelocity`, `AngularVelocity`; `GameScreen` (`camera`, `cursor`,
`size`, `mouse_ray`, `screen_ray`, `world_to_screen`). Its risk list: a
system added to avian's `PhysicsSchedule` (ambiguity detection is Error
there: add `.ambiguous_with_all()` if the schedule build fails); the
avian app tests' timing; bare-World tests spawning `Camera` / `Window`.
G3 is done, not merged yet (fcd79be on
`worktree-agent-af761a9cd158dd929`). What it gives scripts (prelude):
`Animators` param (`set_float` / `set_int` / `set_bool` / `trigger` /
`reset_trigger` / `play` / `crossfade` / `set_layer_weight`; reads
`state`, `state_time`, `get`, `live`, `layer_*`; a wrong name is logged
once and the request not sent) and `AnimatorSystems::Apply` to order
before; UI entity events on the control `UiClicked`, `UiValueChanged
{ value: UiValue }`, `UiEndEdit { text }`; `#[ui_callback] fn f(call:
In<UiCallArgs>, ..)` listed in the Inspector's function picker as
"(Rust)"; `play_sound(&mut commands, handle, volume)`; `Hud` param
(`set_text`, `set_bar`, by name or Entity); `Particles` (`emit`); `Mixer`
param (`set`, `clear`, `transition_to`, `get`); `FullscreenRequest`
(editor maximizes the Game view, the player's window goes fullscreen;
Rhai sends it too); `InputActions` reports an unknown action once
(`get` / `has` stay silent); `keys.axis(KeyA, KeyD)`. New
`editor_runtime::report::ReportOnce`. Its watch list: closures with
elided lifetimes in `run_system_once` tests, `add_ui_callback`'s borrow,
`script_functions`' match guard, `EntityEvent` derives with extra fields.
`sample_project/src/ui_demo.rs` will log "no #[ui_callback]" until it is
rewritten.
G1 is done, not merged yet (774cfb8 on
`worktree-agent-ab9b458a4c0d8f93a`). What it gives scripts (prelude):
`Added<T>` / `Changed<T>` right on every Play (Unity's Start): at
Editing → Playing each game schedule is rebuilt once through a
`ScheduleBuildPass` (`RestartPass`) that sets the game systems' last-run
tick to "never ran" (the only public way to reach scheduled systems
mutably in Bevy 0.19.1); `PlayTime` (`elapsed_secs()`, Paused doesn't
count, reset at Play, not at a scene switch: Rhai's rules);
`SceneObjects` param (`find`, `find_all`, `with_tag`, `child(root,
"A/B")`, `name`, `parent`, `children`; the name index lives for one
system run in a hand-written `PerRun` SystemParam with `unsafe impl`:
review it); `SceneSwitch::reload()` / `load_index(i)` / `current_index()`;
`ObjectRef` for references to other objects. Review before keeping
`ObjectRef`: it stores `Entity::PLACEHOLDER` for "empty" so the existing
`Entity` widget shows it, which is a sentinel (owner's rule: no sentinel
values). The clean fix is an Inspector widget for `Option<Entity>` in
`crates/editor/src/ui/object_field.rs` (today its "Some" is greyed out
because `Entity` has no `Default`); then scripts write
`#[entities] pub target: Option<Entity>` and `ObjectRef` goes. New
dependency `indexmap` (already in the graph) in `crates/runtime`.
All three are merged (f8bd950) and `ObjectRef` is gone: `Option<Entity>`
fields got their own object field in the Inspector
(`option_entity_mut` in `ui/object_field.rs`; not seen live yet). The
merged engine is compiling in the project graph (first full compile of
the API agents' code). Two agents run on top of it (worktrees, no cargo):
the rewrite of the 12 sample scripts on the new API (+ notes with the
scene swap list), and docs/RUST_SCRIPTING.md (+ pointers in GAME_CODE.md,
SCRIPTING.md, README.md; its report lists statements to verify live).
Also live now: the stock editor hands over to a built project editor
(API up in 1.9 s); on a new empty project `editor.create_script` made the
package, built, restarted and had the component after 16.7 s;
`--no-game-code` (written, not run) opens without building.
After they are merged: rewrite the 12 sample scripts against the new API
(they must get shorter), build `sample_project`, swap the `Script`
components in its scenes for the Rust ones through the editor, then
docs/RUST_SCRIPTING.md.

Live checks of the merged UI so far (hidden editor on `hello_rust`,
2026-11-10): the merged editor crate had ONE compile error (the lead's own
borrow in `poll_recompile`); `editor.scripts` lists files / modules /
components; the Assets panel shows the Scripts root with the ⚠ mark on a
file without its `mod` line; the Assets menu and the status bar's ✔ are
there; `editor.preferences` reads, refuses `custom` without a command,
turns Auto Recompile off and on (it created
`%APPDATA%/BevyEditor/preferences.ron` with the defaults: remove it with
saferm when testing is over). Bug found and fixed (rebuild running):
`editor.create_script` started a build and the file watcher's echo marked
"changed while compiling", so a second build ran, found nothing to do and
called the editor up to date although the first build's binary was never
loaded. Now `create_script` leaves the trigger to the watcher, and
`GameCode::newer_binary_built` remembers that this process is older than
what is built. Still to check after the rebuild: DoorOpener appears after
`create_script`, the drag of a script row, Delete, the error indicator.

Agents (1) and (2) are merged (6218f3f). Still open from their reports:
- regenerate the method table in docs/LLM_CONTROL.md with
  `bevy-editor-mcp docs` (`api_spec`'s `docs_method_table_is_up_to_date`
  fails until then); docs/SCRIPTING.md line 34 says "➕ Script", the entry
  is "Rhai Script" now;
- `editor.preferences` writes the owner's real
  `%APPDATA%/BevyEditor/preferences.ron`: read it first, put it back after
  testing; never test the open-in-editor paths (they start VS Code);
- check live: `editor.scripts {show:true}` after `editor.create_script`;
  a file without its `mod` line shows `declared: false` and the ⚠ mark; a
  script row dragged on the Inspector / a Hierarchy row with
  `editor.ui_drag` adds its component as one undo step; the card's
  "📜 file.rs" button (screenshot only); row ▸ Delete moves the file to
  `.editor/deleted/` and drops the `mod` line; `editor.delete_asset`
  still works (the delete path is shared now); the status bar's spinner /
  red error count / Play greyed with the reason (screenshots);
- known gaps: a click on a script row doesn't show the file in the
  Inspector; a script dropped exactly on an object field is swallowed by
  `object_field.rs` (it takes any payload); an egui ComboBox inside the
  Preferences modal may close it (unverified). (Fixed since:
  `Cmd::RecompileGame` is offered in the stock editor on a project with
  code.)
- docs/RUST_SCRIPTING.md is written and merged (555 lines). Statements in
  it that are from the code only, to verify live: Build Game with a
  project's code; reload-on-focus with a focused window; a file saved
  during Play compiles after Stop; `--no-game-code`; the troubleshooting
  messages; its three small examples (Bobber, an `On<Add, Door>` observer,
  a `#[scene_gizmos]` system) were never compiled: compile them in the
  test project. Rows it left out of the Unity table: `OnDestroy`,
  `OnEnable` / `OnDisable` (does `On<Remove>` fire at Stop or while
  editing? find out, then add them).

Rules for this session: every editor run is `--background --port 15799`
from `target\mine` (the owner asked again 2026-11-10: nothing may pop up on
their screen); scratch scripts live in the session scratchpad
(`boot_time.py`, `pe_exports.py`); builds at 2 jobs.

**Session 5: the owner's final-test toolset** (owner, 2026-11-08: "Things i
will need for sure for final test are: ... trigger collisions and read
collision events, Static and Dynamic rigidbodies, raycasts, terrain, ...
Scatter objects using mouse ... Objects that follow Curves ... NavMesh,
system similar to Unities ProBuilder ... bolean operations ... custom IK
system, for Foot planting ... hands or Head follow targets ... multichain
IK"). Physics events, body types and raycasts already exist (PHYSICS.md).
Eight parallel agents, each on one tool; Scene-view tools share one
`SceneTool` enum (`ui/scene_tools/`):
1. ☑ Terrain (TerrainData file, chunked mesh, splat layers, heightfield
   collider, Raise / Set Height / Smooth / Paint brushes, noise generator).
2. ☑ Splines (Spline, SplineAnimate, SplineInstantiate, SplineExtrude, knot
   editing in the Scene view).
3. ☑ Scatter brush (paint prefabs / models on surfaces, random scale /
   rotation / normal alignment, Shift erases).
4. ☑ ProBuilder-like modeling (ProMesh, shapes, vertex / edge / face editing,
   extrude, inset, export GLB).
5. ☑ Mesh booleans (CSG union / subtract / intersect on ProMesh).
6. ☑ NavMesh (NavMeshSurface bake, NavMeshAgent, path queries, scripts).
7. ☑ IK (two-bone, chain FABRIK, look-at / multi-aim, foot placement).
8. ☑ Arena test game: base mechanics ported from the owner's
   `s4league-bevy` with own level, models and name, one bot, no multiplayer
   (never its extracted assets); its GAPS.md lists the tools still missing.
Merged, compiled, live-tested, gated; checkpoint in dist.

**Session 6: the gaps the arena port found** (`games/arena_test/GAPS.md`;
six parallel agents, each also moves the arena game onto its feature;
merged, compiled, checked live in the stock editor and the arena game):
1. ☑ CharacterController3d motion API: Move(velocity), gravity scale,
   collision flags and hits, Landed / LeftGround / ControllerColliderHit
   messages, step offset, impulses (A1-A4).
2. ☑ Physics queries for Rust and scripts (layers, Ignore Raycast);
   `editor.raycast / overlap / bounds / drop_to_ground`, spawn with
   components, place between two points; the bot follows NavMesh paths.
3. ☑ Scenes and data: lenient loading (missing fields take defaults),
   unknown components kept as "Missing" and saved back, data assets
   (ScriptableObject), runtime-only components.
4. ☑ Effects: LineRenderer, TrailRenderer, instantiate prefabs from Rust,
   object pools, a one-shot sound at a point.
5. ☑ Third-person camera (shoulder offset, aim mode, impulse shake, orbit
   from code) and HUD fixes (centred offsets, world follow offset, damage
   numbers, hit marker).
6. ☑ Input interactions (Tap / MultiTap / Hold / SlowTap with phases), the
   mouse wheel as a button, per-direction presses on 2D composites.
Follow-ups of session 6 since done: ProMesh script functions and the
NavMesh's thin strips (session 7). Still open: moving a model doesn't
rewrite "model#clip" refs in `.animator.ron` (blend-tree children too).

**Session 7: characters, level building, AI** (four parallel agents from
the final-test list; merged, gated, checked live with synthetic input):
1. ☑ Hitboxes and ragdolls (Ragdoll Wizard, Hitbox layer, hit parts).
2. ☑ Animator blend trees, layers with Avatar Masks, animation events.
3. ☑ ProBuilder part 2: bevel / bridge / edge loop / fill hole / merge /
   mirror / pivot, selection commands, UVs and the UV Editor, vertex
   colours, Poly Shape, script functions.
4. ☑ NavMesh part 2: Recast-style polygons, off-mesh links, carving
   obstacles, areas and costs.
Known follow-ups: additive layers add clip values as they are (Unity
subtracts each clip's first frame); thresholds from clip speeds need root
motion; `anim_play` only reaches Base Layer states; the Ragdoll card lists
full bone paths (cut off: show bone names); the AnimatorLive card prints
raw values (a table would read better). Bevel caps at a vertex with five
or more edges: tested (session 8: a cone's tip, an icosahedron), they hold.

**Session 8: engine parity while the owner's round-3 test is pending**
(owner, 2026-11-09: "jsut do ur thing"; five parallel agents; merged,
gated, checked live with synthetic input):
1. ☑ Shader Graph (`.shadergraph.ron` → WGSL for ShaderMaterial, ~49 nodes,
   Blackboard, Main Preview, `editor.shadergraph_*`).
2. ☑ Particle System part 2 (Shuriken modules, MinMaxCurve / Gradient
   widgets, Scene-view preview of the selected system, presets).
3. ☑ Physics, the rest (sphere / capsule / box casts, rotated overlap_box,
   Physics Debugger queries, Rigidbody Info and forces while playing).
4. ☑ Animation: references follow moved models / masks / controllers, root
   motion, Compute Thresholds, Unity-like additive layers, `anim_play` on
   any layer, Ragdoll card names, AnimatorLive tables.
5. ☑ Prefab Mode (isolation, breadcrumbs, Auto Save) and Prefab Variants.
Known follow-ups: Shader Graph has no per-node previews or copy / paste
between graphs, one texture, 2 colours and 8 numbers per graph, alpha clip
not in shadows; particles have no Trails / Lights / External Forces /
Inherit Velocity modules, mesh particles or shape gizmos, and a Birth
sub-emitter fires once; explosion force pushes at the centre of mass;
Apply's Force / Acceleration act for one step; a moved asset's reference
rewrite is not an undo step; additive layers measure turns in the parent's
space (exact only near the reference pose); Prefab Mode has no In Context
view, variants can't add objects, overrides revert / apply per component;
the Fox's clips walk in place, so no sample shows root motion moving it.

**Session 9: what's not done yet, before the owner's big manual test**
(owner, 2026-11-09: "do maybe what not done yet and then ill do manual test
finally"; eight parallel agents, briefs from the known follow-ups above and
the roadmap's open items; merged, gated, the Recorder added by the lead):
1. ☑ Shader Graph part 2: more properties per graph (textures, a property
   block), alpha clip in shadows / prepass, copy / paste between graphs,
   per-node previews; stretch: Custom Function node, Sub Graphs.
2. ☑ Particles part 3: Trails, mesh particles, Birth sub-emitters for the
   particle's life, Inherit Velocity, Lights, External Forces + Force Field,
   shape gizmos.
3. ☑ Follow-ups: the game's screen in Startup / PostUpdate / Last, pointer
   drags in game UI, Unity's explosion force, Apply over a duration, additive
   layers in bone-local space, a root-motion sample model, `.gltf` external
   texture `.meta`, asset-move reference rewrites as one undo step.
4. ☑ Prefabs part 3: overrides per property (Apply / Revert a field, the
   Overrides dropdown), variants add / remove objects, Prefab Mode In
   Context, the rest of Unity's prefab menu.
5. ☑ Animation window: property clips (`.anim.ron`) for any field, the
   Animation component and Animator states playing them, dopesheet, curves,
   Record mode, events.
6. ☑ UI: scrollbars, masks, world-space canvas, rotate / pivot / canvas
   outline in the Game view, Visualize navigation.
7. ☑ Audio Mixer (groups, snapshots, exposed parameters, mixer window) and
   lean builds (only the assets the build's scenes use, a build report).
8. ☑ Lighting window: skybox (procedural / cubemap / panoramic),
   environment lighting and reflections, Reflection Probes (bake /
   realtime).
Known follow-ups: multi-scene editing; Shader Graph Custom Function node
and Sub Graphs, Position Offset in shadows; particle shape-gizmo handles,
Trails' Ribbon Count, mesh particles on the GPU; per-field bold labels for
prefab overrides (the reflection UI has no per-field hook), apply targets
past two levels, Gray context for objects that respawn while in context;
Inspector tint of animated / recorded fields, Ctrl+drag key duplicates;
Content Size Fitter / Aspect Ratio Fitter / Toggle Group, walls blocking
world-space canvas clicks, a game's `Single<&Camera>` fails while a
world-space canvas exists (its texture camera); mixer effects and level
meters (bevy_audio has neither); Light Probes (irradiance volumes),
lightmaps; the game's screen in First / PreUpdate.

**Owner's test session 4** (`TestingFeedbackHistory/FeedbackSession4`; five
parallel agents, merged, checked live with synthetic input). Items:
1. ☑ Multi-select in Assets (Ctrl / Shift click, group move and delete).
2. ☑ A click on empty space in Assets deselects.
3. ☑ Texture Import Settings like Unity's, stored in Bevy's own `.meta`
   (editor and built game), with the channel preview.
4. ☑ Model parts as expandable rows in Assets; Duplicate (make editable) a
   clip (`.anim.glb`), material or texture; Extract Materials / Textures
   with Unity's material remap (`<model>.materials.ron`, ships with builds).
5. ☑ No "Scene0": the model's own nodes sit under the object.
6. ☑ Clip fields like Unity's object fields (◎ picker, drag and drop, own
   model's clips first), always storing "model#clip"; "Other models" gone.
7. ☑ Any rename ends on Escape (cancel) or a click elsewhere (keeps); the
   name is selected without its extension.
8. ☑ The Animator window uses the same clip field (and From Clip...).
9. ☑ UI demo: the editor took the pointer from the playing game mid-click
   (egui "used" the pointer while the button was held), so releases never
   reached the game's buttons. `pointer_capture.rs` leaves the Game view's
   picture to the game; `editor.ui_click` now holds the button 2 frames.
10. ☑ Dropping a file on the Inspector adds and assigns its component.
11. ☑ Ctrl+Shift+F Align With View (and Ctrl+Alt+F Move To View).
12. ☑ Renamed / edited model parts survive Play / Stop (model overrides on
   the prefab-override machinery); the wolf controller's plain clip names
   get a Fix to full references, so the corrupted wolf's clips play on the
   plain wolf.
Follow-ups: moving or renaming a model doesn't rewrite `"model#clip"`
references in `.animator.ron` files; a `.gltf` whose external texture has a
`.meta` gets Bevy's settings-type error (the texture import loader wins).

**Owner's test session 3** (`TestingFeedbackHistory/FeedbackSession3`, the
prototype test). FBX import and Ctrl+click confirmed working. Items:
1. ☑ Opening a scene from the Assets panel with unsaved changes crashed the
   editor (queued UI actions ran with the UI state checked out).
2. ☑ Runtime components flickered on an FBX model with an Animator: its file's
   root asset was dropped and reloaded in a loop (now held by `GltfFile`).
3. ☑ Drag files from Explorer into the Assets panel (hovered or open folder).
4. ☑ Right-click in the Assets panel: Create, Import New Asset..., Show in Explorer.
5. ☑ F2 renames (Hierarchy, Assets).
6. ☑ Model Import Settings like Unity: Model / Rig / Animation / Materials tabs,
   3D preview, per-clip preview (play, scrub, speed), drop another model on it.
7. ☑ Rig types: Generic (bone-name matching, the wolf case) and Humanoid
   (avatar mapping, rest-relative retargeting); other models' clips in the Animator.
8. ☑ Animator window with a node graph (Unity's).
9. ☑ (session 4) ModelAnimation's Clip field is a plain text box (a long "models/x.fbx#run"
   shows as "mode"): give it the Animator's Motion picker (own clips + other
   models' clips) through a `#[reflect(@AssetField::AnimationClip)]` field kind.
10. ☑ (session 4) Assets > Create > Scene.

**Prototype checkpoint** (owner, 2026-11-08: "I will import some GLB / FBX,
assign animations, use a Character Controller ... make a very small game
prototype"): FBX import, the Animator and the third-person player are in
(dist/BevyEngineEditor/PROTOTYPE_GUIDE.txt); waiting for the owner's
prototype test. Known gaps listed there (blend trees, root motion, step-up,
sprint, instantiate of an .fbx path).

**Owner's test session 2** (`TestingFeedbackHistory/FeedbackSession2`): all
nine done and checked live (synthetic input). Open from it:
1. ☑ (session 4: the editor took the pointer mid-click) ui_demo's Dropdown: works with synthetic clicks (normal and maximized
   Game view); asked the owner whether the list doesn't open or picking does
   nothing. (The toggle's tick, the input caret and Fullscreen are fixed.)
2. ☑ The Time page was cramped in the narrow right dock: below 520 points
   the categories are a dropdown and the page gets the full width.

**Owner's test session 1** (`TestingFeedbackHistory/FeedbackSession1`): make
it work like Unity, so Unity users can work in Bevy. In order:

Done: all of session 1 (see DONE.md). Next, while waiting for session 2
(from the owner's Unity screenshots in FeedbackSession1):
5. ☑ Quality settings (shadow resolution, distance, cascades, soft shadows;
   anti-aliasing stays per camera on CameraEffects).
6. Owner's rule (global CLAUDE.md): code knows, it doesn't guess. Audit the
   editor for "remember the last value and compare" and interval re-checks:
   give each an explicit event, or a comment why none exists (another
   program's files). Done: Play / Stop / view switch (UiRequests); the OS
   file watcher (file_watch.rs) for project.ron, the open scene, the Code
   tab's file and the Assets listing; the source index (its own OS watch on
   the index roots, woken by changes, Refresh or Stop); the Hierarchy's
   roots and search (observers on ChildOf / Transform / Node / Name /
   EditorOnly / IsResource add and remove); the scripts' entity snapshot
   (rebuilt whole only when marked stale; removals noted by observers).
   Script hot reload (compiled scripts and their params): an OS watch on
   the assets folder, on in the editor, off in a built game; the 0.5 s
   file checks are gone. code_errors reads the log queue each frame and
   checks staleness when the source index sees files change. Kept, with
   the reason in a comment: the Systems list capture every 2 s (Bevy has no
   event for schedule edits).

## Roadmap: engine features (Unity parity)

The editor is not "done": these are the engine areas still to build, in
order. ✅ have · ◐ partly · ☐ missing. Each milestone ends with live checks,
smoke tests, docs and a fresh `dist/` for the owner to test.

**M1. UI system + a visual UI editor** (the owner: "making UI via code is a
huge pain"; design in docs/UI_SYSTEM.md, code in crates/game_ui). Now: ◐
HUD components, games' own bevy_ui code runs and is clickable.
- ✅ UI objects like Unity's uGUI on top of bevy_ui: Canvas (screen space,
  scaler), Panel, Text, Image, Button, Toggle, Slider; layout groups;
  GameObject ▸ UI; `on_click` / `on_value_changed`; `editor.ui_layout`.
- ✅ Input Field, Scroll View and Dropdown; scrollbars, masks and a
  world-space canvas (session 9).
- ☑ A canvas without a camera set draws with the primary camera rendered
  last (highest order); a tie of primary cameras is warned about. (A
  separate overlay camera was left out: game code doing Single<&Camera>
  would see it.)
- ◐ M3 Physics: Joint3d (Fixed / Hinge / Slider / Ball / Spring, limits,
  motors, break force, on_joint_break, Scene view gizmos) and collision
  layers with the Layer Collision Matrix (Project Settings ▸ Physics,
  raycast_layers) and physics materials as assets (*.physics.ron, combine
  modes, hot reload) and the Physics Debugger (filters, contacts, stats,
  selected body), script overlap queries (overlap_sphere / overlap_box /
  check_sphere, with layers) and the character controller on its layer's
  matrix row done; session 8: physics queries in the debugger (cast a ray /
  shape from the Scene view), a rotated overlap_box, sphere / capsule / box
  casts for scripts.
- ☑ Tags (Unity's Tags & Layers ▸ Tags): project list, the Inspector's
  Tag row, find_with_tag / this.tag, editor.find {tag}.
- ◐ M2 Input system (docs/INPUT_SYSTEM.md): actions in project.ron, the
  runtime InputActions, script functions, Project Settings ▸ Input with
  Listen and live values, editor.input_actions, KeyboardController and
  CharacterController3d on the Move / Jump actions, UI keyboard / gamepad
  navigation with Navigate / Submit / Cancel, rebinding while playing with
  overrides kept in player prefs, the Input Debugger, held-direction
  repeat in UI navigation, disabled controls skipped, UiNavigation
  (Unity's Navigation modes, explicit neighbours) and the Game view's
  Visualize arrows (session 9).
- ✅ RectTransform placement (anchors, pivot, offsets) and the Inspector's
  Rect Transform card with Unity's anchor presets (Shift / Alt).
- ✅ Editing UI in the Game view: select / move / resize with handles and
  snapping to the parent's and siblings' edges and centres, rotate, pivot,
  a canvas outline, multi-move (ui/ui_edit.rs).
- ✅ Events without code: On Click / On Value Changed lists (call a script
  function, show / hide, load a scene), `on_click` / `on_value_changed`
  callbacks, Unity's compact rows in the Inspector (action + function on one
  line, the object under it; the function picked from the target's script).
- ✅ Styles: fonts as assets (UiText.font), 9-slice borders (UiImage
  slice_border), Presets (Unity's) for a reusable look of any component.
- ✅ UI prefabs (a menu screen, or a whole Canvas, as a prefab: instances
  are GhostNodes) and screens switched by scripts (instantiate, `parent`,
  `visible`, destroy).

**M2. Input system** (Unity's Input System; status in the ◐ M2 line above).
- ✅ Actions edited in Project Settings ▸ Input (Listen, live values),
  bindings for keyboard, mouse and gamepad, axes and 2D composites.
- ✅ Scripts read actions (`action_pressed("Jump")`, `action_vector("Move")`).
- ✅ Gamepads (Bevy's gilrs), UI navigation (Navigate / Submit / Cancel).
- ✅ Rebinding while playing (start_rebind, overrides in player prefs),
  player prefs (Unity's PlayerPrefs) for scripts.
- ✅ Input Debugger (Window ▸ Input Debugger: devices, controls, actions).

**M3. Physics, the rest.** Now: ✅ RigidBody3d (kinds, mass, damping,
gravity scale, axis locks, CCD), Collider3d (box, sphere, capsule, cylinder,
convex / mesh), character controller, raycasts, trigger / collision events in
scripts, 2D physics on sprites, gravity / timestep in Project Settings.
- ✅ Joints (avian3d): fixed, hinge (limits, motor), slider, ball, spring;
  break force; Scene view gizmos.
- ✅ Layers and the Layer Collision Matrix (Project Settings ▸ Physics), Tags.
- ✅ Physics materials as assets (friction, bounciness, combine modes).
- ✅ Physics Debugger (filters, contacts, counts, the selected body),
  overlap queries for scripts.
- ✅ Forces / impulses in the Inspector while playing (session 8: the
  Rigidbody card's Info and Apply rows).

**M4. Project and build.** ✅ Tags & Layers, Quality (shadows; vsync on
Player), Build Settings (Scenes In Build, load_scene(index)), texture and
model import settings (sessions 3-4), lean builds with only the assets the
build's scenes use (session 9).

**M5. Later.** Done since: Animator, NavMesh, terrain, nested prefabs and
prefab variants (sessions 3-8), the Audio Mixer, lighting / reflection
probes, the Animation window (session 9). Still to do: multi-scene editing,
Light Probes, lightmaps.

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
- Pointer drags reach a game in editor-window pixels while its UI is
  scaled to the Game view: Bevy's own slider widget (in a game's code)
  moves slower or faster than the pointer in the editor. UiSlider maps
  positions instead; a general fix would scale `Pointer<Drag>` distances
  for game cameras.
- Script lint: add rules as authors hit new Rhai traps (keep the scanner
  small; every rule needs a test and must stay quiet on the games' scripts).

Found while preparing the release (2026-12-19; what a person and an LLM
making a whole game together would miss first, by how much it blocks):

*Game code reload (new, `crates/editor/src/hot_reload`)*
- Check it on Windows (the owner's platform) and macOS: the shared-library
  build of Bevy (PE's 65,535 export limit is the known risk), loading a
  second copy of a library next to the first, DLL search paths when the
  editor is not started through cargo. `python tools/reload_smoke_test.py`
  against a running editor is the check; the code type-checks for Windows. The CI workflow has an on-demand
  Windows build for the first part. Until then the fallback is the editor
  without hot reload (docs/GAME_CODE.md).
- An end-to-end test of a reload in CI (headless editor, edit a file of a
  test game, wait for `generation`), next to the unit tests.
- A game's plugins that set up rendering in the render app are not loaded
  (`games/loading_screen` warns): build the render sub-app's part too.
- `cargo build --workspace` in a terminal overwrites the game's library
  files (one full rebuild in the editor afterwards). Giving the editor's
  build its own artifact names would end that.
- Bodies in trait impls (`Default`, `Clone`…) force a full build; most of
  them could keep the identity if the engine's pointers to them were
  refreshed on load. Helpers two calls below such a body are not followed
  (`signature.rs`): after an edit to one, the engine's own calls into the
  old library keep the old behaviour until a full build.
- The build after a one-line edit is rustc's incremental build of the
  whole edited crate: 2 s for 3,500 lines, 13 s for 12,000 (7 s
  unoptimized). Faster would need the Cranelift backend (nightly), or
  patching single functions instead of loading a new library.
- Old libraries stay in memory until the editor closes.

*Making a whole game*
- Saving a game: nothing beyond PlayerPrefs. A save file of chosen
  components / resources (slots, versions) for Rust and scripts.
- Scenes: no additive loading and no objects that survive a scene change
  (scripts have `global_set` data only).
- 2D: no tilemaps; physics is 3D (avian3d) only.
- Shipping: Build Game packages for the OS the editor runs on, without an
  application icon or version information; no web or mobile targets.
- Text: no localization tables.
- Multiplayer: nothing in the engine (a game can bring its own crate).

*Working on a project*
- File ▸ Open Project lists the engine's own projects (`sample_project`,
  `games/*`) and takes a typed folder: no folder picker, no list of recent
  projects, and a project without Rust code can't be created from the menu
  (`--project <new folder>` makes one).
- No "Create ▸ Rust Component" in the Assets tab (write the file, add the
  `mod`, show it in Add Component after the reload).
- Rust-code projects live inside the engine's workspace (`games/`); a
  project in a folder of its own needs a workspace template that depends on
  the engine by path or git.

## Rules for working here
- Build and test with `cargo build --workspace` / `cargo test --workspace`
  (2 jobs, 2 test threads); never `-p` (it rebuilds Bevy with other features).
- UI tests: only through the editor's API (screenshots, synthetic input), never
  the real mouse or keyboard, and without moving or focusing the window.
- After a feature: smoke test, docs, commit, refresh `dist/`.
- One owner checkpoint only: the release exes in `dist/BevyEngineEditor`
  (a project the owner made there is theirs: never overwrite it), with
  TEST_CHECKLIST.txt for what changed. No extra checkpoint folders.
- The owner makes their projects on another drive (`E:`): a check of New
  Project, a template or compiling runs there once too, not only in a
  folder of the repository (2026-11-11: their first project failed on
  `E:` with what every check on `C:` had passed).
- Independent features go to parallel agents in worktrees (they don't run
  cargo); the lead prepares shared hooks first (e.g. `SceneTool`), merges,
  compiles, tests live and keeps the agents fed.
- Ports of the owner's games copy mechanics' code, never a commercial
  game's extracted assets, name or look.
