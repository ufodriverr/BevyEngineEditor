# Built-in components

Every component you can add from the inspector's **Add Component** menu (or with
`world.insert_components` over the API), grouped by menu category. All of them are
plain scene data: they are saved in `.scn.ron` files, and the engine builds the
runtime pieces (meshes, cameras, sounds, UI nodes, particles…) from them.

* **Edit mode**: rendering components (meshes, materials, models, lights, cameras,
  camera effects) are live; gameplay components do nothing unless they have a
  `preview` flag.
* **Play mode**: everything runs. **Stop** restores the scene exactly as it was and
  removes everything created while playing (sounds, HUD nodes, particles, spawned
  objects).

Type paths are what scene files and the remote API use (e.g.
`"editor_gameplay::particles::ParticleEmitter"`). Colours are Bevy `Color`s
(`Srgba((red: 1.0, green: 0.5, blue: 0.0, alpha: 1.0))` in RON).

Sources: `crates/runtime/src/components.rs` (runtime), `crates/scripting/src/lib.rs`
(Script), `crates/gameplay/src/*.rs` (standard library).

## Object fields

A field that names a file or a scene object is shown like Unity's object
field: icon, name and type (`📜 trigger_zone (Script)`), `None (Texture)` when
empty, `Missing (Model)` in red when the file is gone. Drop a matching file
from the Assets panel on it (a wrong type is refused), or a row from the
Hierarchy on an object field; click it to see where it is (the file in the
Assets panel, the object in the Hierarchy, outlined for a moment); double-click
to open it (a script or shader in the Code tab, a scene, a material or texture
in the Inspector) or select the object; ☉ opens a picker with the project's
matching files (Assets) or the scene's objects and the files the scene uses
(Scene), with a search. The saved value is still the path relative to
`assets/` (or the object's `Name`), so scene files, scripts and the API are
unchanged.

Dropped anywhere else on an object's Inspector (not on a field), a file adds
the component it belongs to and fills it in, like Unity; when the object has
that component already, only the file changes. One undo step. While you drag,
the Inspector's outline (blue: it takes the file, red: it doesn't) and a line
at its bottom say what the drop will do.

| File | What the drop does |
|---|---|
| `.animator.ron` | Animator, its `controller` |
| `.rhai` | Script, its `path` |
| `.material.ron` | the object's material (SharedMaterial) |
| `.physics.ron` | the Collider3d's `material` (needs a Collider3d) |
| `.ogg` `.wav` `.mp3` `.flac` | AudioSource3d, its `path` |
| `.wgsl` object shader | ShaderMaterial, its `shader` |
| `.wgsl` full-screen effect | PostProcessShader on a camera |
| `.png` `.jpg` | the SpriteRenderer's image, else the MaterialSpec's texture |
| `.fbx` `.glb` `.gltf` | GltfModel, when the object has no model yet (refused otherwise: drop it on the Hierarchy row to add it as a child) |
| `.preset.ron` | applies the preset |

The built-in components mark their fields; your own (a ported game's)
components can too, with a Bevy reflect attribute on a `String` field:

```rust
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Door {
    #[reflect(@editor_runtime::AssetField::Audio)]
    open_sound: String,
    #[reflect(@editor_runtime::AssetField::Object)]
    key_holder: String,
}
```

Kinds: `Script`, `Material`, `Shader`, `Effect`, `Model`, `Prefab`,
`ModelOrPrefab`, `Scene`, `Image`, `Audio`, `Font`, `Object` (a scene object's
`Name`). `Entity` fields always show as object fields (click to find, ☉ to
pick, drop a Hierarchy row), and so do `Option<Entity>` fields (an object
reference that may be empty, with a default; mark the field `#[entities]` so
it follows its object when a scene loads, see
[GAME_CODE.md](GAME_CODE.md#start-play-time-and-finding-objects)). A
`DataRef<T>` field (a data asset file of the
game's type `T`, [DATA_ASSETS.md](DATA_ASSETS.md)) is one too, taking only
files that hold a `T`. Code: `runtime/src/asset_field.rs`,
`editor/src/ui/object_field.rs`.

---

## Core

| Component | Type path | Notes |
|-----------|-----------|-------|
| `Name` | `bevy_ecs::name::Name` | Shown in the hierarchy; scripts find entities by name. |
| `Transform` | `bevy_transform::components::transform::Transform` | Position, rotation, scale (local). |
| `Visibility` | `bevy_camera::visibility::Visibility` | `Inherited`, `Visible`, `Hidden`. |
| `ChildOf` | `bevy_ecs::hierarchy::ChildOf` | Parent (set by drag and drop in the hierarchy). |

## Rendering

### MeshPrimitive — `editor_runtime::components::MeshPrimitive`
A procedural mesh (an enum). Gets a default `MaterialSpec` if it has none.

| Variant | Fields |
|---------|--------|
| `Cube` | `size: Vec3` |
| `Sphere` | `radius` |
| `Plane` | `size: Vec2` (XZ plane, faces +Y) |
| `Cylinder` | `radius`, `height` |
| `Capsule` | `radius`, `length` |
| `Cone` | `radius`, `height` |
| `Torus` | `minor_radius`, `major_radius` |

### MaterialSpec — `editor_runtime::components::MaterialSpec`
PBR surface for a `MeshPrimitive` (becomes a `StandardMaterial`).

| Field | Default | Meaning |
|-------|---------|---------|
| `base_color` | light grey | Albedo (alpha < 1 needs `transparent`). |
| `metallic` | 0 | 0 = dielectric, 1 = metal. |
| `roughness` | 0.5 | 0 = mirror, 1 = fully rough. |
| `emissive` | black | Light the surface emits. |
| `emissive_strength` | 1 | Multiplier for `emissive`; > 1 glows with bloom (see `CameraEffects`). |
| `texture` | "" | Base colour texture path, e.g. `textures/brick.png`. |
| `unlit` | false | Ignore lighting. |
| `double_sided` | false | Render back faces. |
| `transparent` | false | Alpha blending. |

### SharedMaterial — `editor_runtime::material_asset::SharedMaterial`
Use a material **file** instead of a per-object `MaterialSpec`, like a Unity
`.mat` asset: every object that points at the same file shares one
`StandardMaterial`, so changing the file changes all of them.

| Field | Default | Meaning |
|-------|---------|---------|
| `path` | "" | Material file relative to `assets/`, e.g. `materials/gold.material.ron`. |

A material file (`*.material.ron`) holds the `MaterialSpec` fields above as
RON; missing fields take their defaults:

```ron
(
    base_color: Srgba((red: 1.0, green: 0.78, blue: 0.34, alpha: 1.0)),
    metallic: 1.0,
    roughness: 0.25,
)
```

* **Create:** Assets ▸ ➕ Material, or a `MaterialSpec`'s ⚙ menu ▸ *Save as
  material asset* (writes `assets/materials/<object>.material.ron` and makes the
  selected objects use it).
* **Assign:** drag the file onto an object in the Hierarchy or the Scene view,
  right-click it ▸ *Assign to selection*, or `editor.set_material` with
  `asset`. Assigning replaces the object's own `MaterialSpec`; objects with a
  custom shader (`ShaderMaterial`) keep it.
* **Edit:** click the file in the Assets panel, or select an object that uses
  it: the Inspector shows the material's fields ("N users" selects them). Edits
  apply to every user at once and are written to the file when you pause
  (comments in the file are not kept). Editing the file in any text editor
  hot-reloads it too. File edits are not part of the scene's undo history.
* `editor.set_material` with individual properties on an object that uses a
  file gives it its own copy first (a warning says so), so only that object changes.

### GltfModel — `editor_runtime::components::GltfModel`
A glTF / GLB model from the assets folder.

| Field | Default | Meaning |
|-------|---------|---------|
| `path` | "" | e.g. `models/windmill.glb`. |
| `scene` | 0 | Which glTF scene to spawn. |

Its parts (the file's nodes) are spawned from the file, like a Unity model
instance: the Hierarchy lists the file's top nodes directly under the object
(the entity Bevy spawns for the glTF scene itself, "Scene0", is not a node of
the file and never shows). Changes to the parts are **model overrides**, saved
with the object (`PrefabOverrides`, by the part's path below the model, e.g.
`Armature/Hips`) and re-applied whenever the model spawns (scene load, the
file reimported, Stop): rename a node, move it, hide it, add components to it
(a collider on a bone, a script on the head) or remove ones you added, put
objects under it, delete it. The part's Inspector marks each overridden
component with a blue bar and a **Revert**; the model object's Inspector shows
how many overrides there are and **Revert all overrides**. Undo / redo cover
them; `editor.prefab_overrides` lists and reverts them for the LLM. Parts stay
where the file puts them (they can't be dragged elsewhere, as in Unity).

Renaming a part does not change what animates it: Bevy binds animation to
the names in the file (`AnimationTargetId`, set when the model spawns), and
the model's own clips, Generic and Humanoid retargeting all match the file's
names, so a renamed bone keeps playing. While an Animator or ModelAnimation
preview plays in edit mode, the Transforms it drives are not recorded as
overrides. Animate it with `ModelAnimation` or an `Animator`.

**Material remap.** After the model's Import Settings ▸ Materials ▸ *Extract
Materials...* (or a `.material.ron` dropped on a slot there), its material
slots use material files instead of the materials inside the model, like
Unity's remapped materials: `<model>.materials.ron` next to the model
(`models/creature_wolf.fbx.materials.ron`, slot name -> file) is applied when
the model spawns, in the editor and in the built game (the file ships with
it), and editing one of the `.material.ron` files changes every object showing
the model. *Remove remap* on a slot brings the model's own material back.

### MeshAsset — `editor_runtime::components::MeshAsset`
One mesh from a file, drawn with the entity's `MaterialSpec` (Unity's
MeshFilter with a mesh asset). Imported games use it for meshes their code built.

| Field | Default | Meaning |
|-------|---------|---------|
| `path` | "" | A glTF mesh primitive, e.g. `models/rock.glb#Mesh0/Primitive0`. |

### ProMesh — `editor_runtime::pro_mesh::ProMesh`
An editable polygon mesh (Unity's ProBuilderMesh): `positions` (local space),
`faces` (polygons as position indices, counter-clockwise from outside, each with
a material slot, a smoothing group and optional UVs) and `materials` (material
files by slot; empty = the object's own material). Made by GameObject ▸
ProBuilder; its Inspector card has **Edit Mesh** (vertex / edge / face editing
in the Scene view), the material slots and **Export to GLB**. See
[MODELING.md](MODELING.md).

### ProShape — `editor_runtime::pro_mesh::ProShape`
The parametric shape a `ProMesh` was made from (Cube, Plane, Cylinder, Cone,
Sphere, Torus, Stairs, CurvedStairs, Arch, Pipe, Prism, Door, each with its
parameters). Changing it rebuilds the mesh; editing the mesh's elements removes
it. Add it to an empty object to get a shape.

### ImportedData — `editor_runtime::components::ImportedData`
Components of an imported game that the editor doesn't know, kept as data
(`components`: a list of `type_path` + `value` as RON). See
[ATTACH_YOUR_GAMES.md](ATTACH_YOUR_GAMES.md#import-the-game-as-an-editor-project).

### GameCamera — `editor_runtime::components::GameCamera`
The scene's camera. Inactive while editing; the primary one renders in Play mode
and in the built game.

| Field | Default | Meaning |
|-------|---------|---------|
| `primary` | true | The camera that renders the game. |
| `fov_degrees` | 60 | Vertical field of view (perspective). |
| `near`, `far` | 0.1, 1000 | Clip planes. |
| `orthographic` | false | Orthographic projection. |
| `ortho_height` | 10 | Visible height in world units (orthographic). |
| `order` | 0 | Render order among cameras. |
| `two_d` | false | A 2D camera (Bevy's `Camera2d`: draws sprites, always orthographic, looking down -Z). GameObject ▸ 2D Object ▸ Camera 2D makes one sized to the 2D view. |

### SpriteRenderer — `editor_runtime::components::SpriteRenderer`
A 2D sprite (Unity's Sprite Renderer), drawn as Bevy's `Sprite` by 2D cameras
(the 2D Scene view and a 2D `GameCamera`). Make one with GameObject ▸ 2D
Object ▸ Sprite, by dropping an image into the 2D Scene view (at the cursor),
or `editor.spawn {kind: "sprite", path, color, size}`. Dropping an image on a
sprite sets its image.

| Field | Default | Meaning |
|-------|---------|---------|
| `image` | "" | Image asset path, e.g. `sprites/ship.png` (drop one from the Assets panel). Empty = a plain rectangle. |
| `color` | white | Tint (the rectangle's colour without an image). |
| `size` | [0, 0] | Size in world units; [0, 0] = the image's own size in pixels. |
| `flip_x`, `flip_y` | false | Mirror the image. |
| `sheet` | [1, 1] | A sprite sheet: the image is a grid of equal frames, columns x rows. |
| `frame` | 0 | The frame to show, row by row from the top left (size [0, 0] = one frame's pixels). |

A sheet's frame grid is built once its image has loaded and is shared by
every sprite with the same image size and grid (Bevy `TextureAtlasLayout`).
Add a `SpriteAnimation` to play the frames.

How the image is filtered comes from its Texture Import Settings (select the
image in the Assets panel): Texture Type Sprite (2D and UI) takes Unity's
sprite defaults, and pixel art wants Filter Mode Point. See
[ARCHITECTURE.md](ARCHITECTURE.md#texture-import-settings).

### Terrain — `editor_runtime::terrain::Terrain`
A Unity-style terrain: heights and painted texture weights in a data file
(`terrains/<name>.terrain`), drawn in chunks with a splat material that
blends up to four texture layers. Make one with GameObject ▸ 3D Object ▸
Terrain (it also gets a `Collider3d`, whose Auto shape is the heightfield);
its Inspector card has Unity's tools (Raise / Lower, Set Height, Smooth,
Paint Texture, Settings). Full reference: [TERRAIN.md](TERRAIN.md).

| Field | Default | Meaning |
|-------|---------|---------|
| `data` | "" | The terrain data file, relative to `assets/`. |
| `size` | [200, 200] | Width (X) and length (Z) in meters, from the object's position. |
| `max_height` | 60 | Meters of the highest possible point (heights are stored relative to it). |
| `layers` | [] | Up to four `TerrainLayer`s: `texture`, `normal_map`, `tile_size` (meters per repeat), `tile_offset`, `metallic`, `smoothness`. |

### CameraEffects — `editor_gameplay::camera_fx::CameraEffects`
Post-processing and fog for the entity's `GameCamera`. Applied in edit mode too.

| Field | Default | Meaning |
|-------|---------|---------|
| `hdr` | true | High dynamic range rendering (forced on when bloom > 0). |
| `bloom_intensity` | 0.15 | Glow around bright pixels. 0 = off, 0.15 natural, 0.5 strong. |
| `tonemapping` | `TonyMcMapface` | `None`, `Reinhard`, `ReinhardLuminance`, `AcesFitted`, `AgX`, `SomewhatBoringDisplayTransform`, `TonyMcMapface`, `BlenderFilmic`. |
| `exposure_ev100` | 9.7 | Exposure value; higher = darker. |
| `msaa` | `Sample4` | `Off`, `Sample2`, `Sample4`, `Sample8`. |
| `fog` | `Off` | `Off`, `Linear`, `Exponential`, `ExponentialSquared`. |
| `fog_color` | blue-grey | Fog colour (alpha scales the strength). |
| `fog_start`, `fog_end` | 10, 60 | Linear fog distances. |
| `fog_density` | 0.05 | Exponential fog density. |
| `fog_sun_color` | transparent | Glow toward directional lights through the fog. |
| `editor_camera` | true | Primary camera only: the editor's Scene-view camera gets the same HDR, bloom, tonemapping and exposure (not fog), so glowing things look the same while editing. |
| `impulse_gain` | 1 | Impulse listener (Cinemachine Impulse Listener): how strongly `CameraImpulse`s shake this camera; 0 = never. |

Becomes Bevy's `Hdr`, `Bloom`, `Tonemapping`, `Exposure`, `Msaa` and `DistanceFog`.
A camera that should only listen for shakes and keep Bevy's look: `hdr: false`,
`bloom_intensity: 0`, `editor_camera: false` (the rest as the defaults).

### Camera shake: CameraImpulse (Cinemachine Impulse)
A `CameraImpulse` message shakes every game camera whose `CameraEffects` listens,
for `duration` seconds, strongest at the start: a small jitter of position (up
to 0.08 m per unit of strength) and turn (1.2 degrees per unit), on top of
wherever the camera put itself (a `ThirdPersonCamera`, a `FollowTarget`, a
fixed camera): it is applied to the camera's world placement after transforms
are propagated, and the camera is put back exactly when the last shake ends.
`strength` 1 is a firm hit. With an `origin`, cameras farther than
`impact_radius` from it feel less, fading to nothing over
`dissipation_distance`; without one (`CameraImpulse::global`) every camera
feels it fully. Game code: `MessageWriter<CameraImpulse>` with
`CameraImpulse::global(strength, seconds)` or `CameraImpulse::at(point, strength, seconds)`.
Scripts: `camera_impulse(strength, seconds)`, `camera_impulse(strength, seconds, position)`.

### CameraImpulseSource — `editor_gameplay::camera_fx::CameraImpulseSource`
Makes impulses from an object (Cinemachine Impulse Source): an explosion, a
landing, a gun. Code writes `source.impulse_at(position)`; a script calls
`generate_impulse(this)` (or the object's name).

| Field | Default | Meaning |
|-------|---------|---------|
| `strength` | 1 | 1 = a firm hit. |
| `duration` | 0.3 | Seconds the shake lasts. |
| `impact_radius` | 4 | Cameras within this distance feel it fully. |
| `dissipation_distance` | 20 | Beyond the impact radius it fades out over this distance. |

## Post-processing

Unity's post-processing stack, on a camera (Add Component ▸ Post-processing).
They act in the Game view while editing too; the Scene view is drawn
without them. Defined in `crates/gameplay/src/post_fx.rs`.

### ColorAdjustments — `editor_gameplay::post_fx::ColorAdjustments`
Unity's Color Adjustments and White Balance, written into Bevy's
`ColorGrading` (every 3D camera has one; removing this puts it back to
neutral). Hue, white balance and contrast are applied only in Bevy's HDR
tonemapping pass, so the camera gets `Hdr` while they are used (and loses it
again on removal, unless `CameraEffects` wants it).

| Field | Neutral | Meaning |
|-------|---------|---------|
| `exposure` | 0 | Brightness change in stops: +1 = twice as bright. |
| `contrast` | 1 | 0.5 = flat, 1.5 = punchy. |
| `saturation` | 1 | 0 = black and white, 1.5 = vivid. |
| `hue_shift` | 0 | Turns every color around the color wheel, in degrees. |
| `temperature` | 0 | Below 0 cooler, above 0 warmer; about -0.1 .. 0.1. |
| `tint` | 0 | Below 0 greener, above 0 more magenta; about -0.1 .. 0.1. |

### Bevy's own effects
Offered as they are (their fields are Bevy's, documented on docs.rs):

| Component | Look |
|-----------|------|
| `Vignette` | darker (or colored) edges |
| `ChromaticAberration` | color fringes toward the edges |
| `DepthOfField` | blur away from `focal_distance` (Gaussian or Bokeh) |
| `MotionBlur` | blur along the camera's and objects' motion (adds a motion-vector prepass) |
| `Fxaa`, `Smaa` | screen-space anti-aliasing (with SMAA, set `CameraEffects.msaa` to `Off`) |
| `ContrastAdaptiveSharpening` | sharpens the image |

A custom effect in WGSL is a `PostProcessShader` (docs/SHADERS.md).
Through the API, a float JSON can't hold is written as "inf" / "-inf" /
"NaN" (`DepthOfField.max_depth` is "inf" by default) and read back the same
way.

## Light

Bevy's own light components, edited directly: `DirectionalLight`
(`bevy_light::directional_light::DirectionalLight`: `color`, `illuminance` lux,
`shadow_maps_enabled`…), `PointLight` (`color`, `intensity` lumens, `range`,
`radius`, `shadow_maps_enabled`…) and `SpotLight` (point light fields plus
`inner_angle`, `outer_angle`).

## Scene

### Environment — `editor_runtime::components::Environment`
One per scene: Unity's Lighting settings (Window ▸ Rendering ▸ Lighting edits
it; the full guide is [LIGHTING.md](LIGHTING.md)).

| Field | Default | Meaning |
|-------|---------|---------|
| `clear_color` | dark blue-grey | Background colour when there is no sky. |
| `ambient_color` | white | Ambient light colour (source Color). |
| `ambient_brightness` | 300 | Ambient light in cd/m² (sources Color and Gradient). |
| `sky` | Procedural | `kind` None / Procedural / Cubemap / Panoramic / SixSided, `procedural` (Unity's Skybox/Procedural settings), `texture`, `faces`, `tint`, `exposure`, `rotation`. |
| `sun` | "" | The directional light that is the sun (empty: the brightest). |
| `ambient_source` | Skybox | Skybox / Gradient / Color. |
| `ambient_gradient` | Unity's | Sky, equator and ground colours (source Gradient). |
| `ambient_intensity` | 1 | Source Skybox: Intensity Multiplier. |
| `reflections` | Skybox, 128, 1 | `source` Skybox / Custom, `cubemap`, `resolution`, `intensity`. |

Scenes saved before the sky fields load with no sky and the flat ambient
colour (they look as they did).

### ReflectionProbe — `editor_runtime::lighting::probe::ReflectionProbe`
GameObject ▸ Light ▸ Reflection Probe. `mode` (Baked / Realtime), `refresh`
(OnAwake / EveryFrame / ViaScripting), `time_slicing`, `size` (10 m),
`offset`, `blend_distance` (1 m), `intensity` (1), `box_projection`,
`resolution` (R128), `near` / `far`, and `baked` / `baked_diffuse` (the
files the bake writes into `assets/lighting/<scene>/`). See
[LIGHTING.md](LIGHTING.md#reflection-probes).

## Spline

Unity's Splines package; the full guide is [SPLINES.md](SPLINES.md). Type
paths: `editor_runtime::spline::<Name>`.

| Component | Fields (default) | What it does |
|-----------|------------------|--------------|
| `Spline` | `knots` (each: `position`, `tangent_in`, `tangent_out`, `rotation`, `mode` Auto / Linear / Mirrored / Continuous / Broken), `closed` (false) | A curve in the object's local space. Inspector: knot list and **Edit Spline** (the Scene view's Spline tool). |
| `SplineAnimate` | `spline` (object name; empty = nearest parent with a Spline), `method` (Duration / Speed), `duration` (5), `speed` (2), `loop_mode` (Once / Loop / PingPong), `align` (None / Forward / ForwardAndUp), `forward_axis` (NegZ), `start_offset` (0), `play_on_start` (true) | Moves its object along the spline while playing; scripts `spline_play()` / `spline_pause()` / `spline_seek(t)`. Inspector ▶ Preview runs a stand-in along it while editing. |
| `SplineInstantiate` | `items` (`source`: primitive, model or prefab; `weight`), `spacing` (Distance / Count), `distance` (1), `count` (10), offset / rotation / scale ranges, `uniform_scale`, `align` (true), `forward_axis`, `seed` (1) | Copies along the spline on the same object; generated (not saved), rebuilt when the spline or settings change and at load. |
| `SplineExtrude` | `shape` (Tube {radius 0.25, sides 12} / Road {width, thickness}), `segments_per_meter` (4), `uv_tiling` (1), `caps` (true), `collider` (false) | A mesh along the spline on the same object, drawn with its material; `collider` adds a static mesh collider while playing. |

## Behaviour (Play mode)

| Component | Fields (default) | Behaviour |
|-----------|------------------|-----------|
| `Rotator` | `axis` (Y), `degrees_per_second` (90) | Spins around a local axis. |
| `Oscillator` | `axis` (Y), `amplitude` (0.5), `frequency_hz` (0.5) | Sine-wave motion around the start position. |
| `Mover` | `velocity` (0) | Constant world-space velocity. |
| `Tag` | a name (`Tag("Player")`) | The object's tag (Unity's GameObject.tag), set in the Inspector's header (Tag, under the name) from the project's tags (`project.ron` `tags`, Project Settings ▸ Tags; Unity's built-ins Untagged, Respawn, Finish, MainCamera, Player, GameController). No component = Untagged. Scripts: `find_with_tag`, `this.tag`; `editor.find {tag}`. |
| `KeyboardController` | `speed` (5), `face_movement` (true), `allow_vertical` (false) | The project's Move input action (WASD, arrows, left stick) on XZ; Jump / Crouch (Space / C, gamepad South / East) up / down. Rebind them in Project Settings ▸ Input. |
| `FollowTarget` | `target` (name), `offset` (0,5,10), `smoothing` (5), `look_at` (true) | Follows another entity by name, optionally looking at it. |
| `ThirdPersonCamera` | `target` (name), `distance` (4, zoom 1.5 – 8), `pivot_offset` (0,1.4,0), pitch limits (-40° – 70°), `mouse_sensitivity`, `stick_speed_degrees`, `avoid_walls` (true), `lock_cursor` (true), `shoulder_offset` / `camera_side` / `vertical_arm_length` (over the shoulder), `aim_*` (aim mode) … | Unity's Cinemachine FreeLook and 3rd Person Follow, lite: orbits the target with the mouse / right stick (Look action), zooms with the wheel (Zoom action), sits over a shoulder, blends to aim mode, pulls in in front of walls; game code steers it with `CameraRigRequest`s. On the game camera. See [PHYSICS.md](PHYSICS.md#thirdpersoncamera-cinemachine-freelook-and-3rd-person-follow-lite). |

Type paths: `editor_runtime::components::<Name>` (`ThirdPersonCamera`:
`editor_physics::third_person::ThirdPersonCamera`, it needs physics for its
wall check).

## Scripting

### Script — `editor_scripting::Script`
| Field | Meaning |
|-------|---------|
| `path` | Rhai file in the assets folder, e.g. `scripts/spinner.rhai`. |
| `params` | Values for the script's `param("name", default)` calls, filled from the script source; edit them per object (see [Parameters](SCRIPTING.md#parameters-inspector-fields)). |

`start()` runs once when Play starts, `update(dt)` every frame. See
[SCRIPTING.md](SCRIPTING.md). Scripts talk to the components below through events
(see [Script events](#script-events)).

## Audio

### AudioSource3d — `editor_gameplay::audio::AudioSource3d`
Plays a sound while the game runs. Files are **Ogg Vorbis (`.ogg`)** — the format
Bevy's default features decode (`.wav`/`.mp3` need extra Bevy features).

| Field | Default | Meaning |
|-------|---------|---------|
| `path` | "" | e.g. `audio/ambient_loop.ogg`. |
| `output` | "" | The Audio Mixer group it plays through (Unity's Output): `audio/main.mixer.ron#SFX`; the Inspector lists every mixer's groups. Empty: no mixer. See [AUDIO.md](AUDIO.md). |
| `volume` | 1 | Linear volume (times the mixer group's gain). |
| `speed` | 1 | Playback speed (also pitch). |
| `looped` | false | Repeat forever. |
| `play_on_start` | true | Start when Play starts (or when spawned during play). |
| `spatial` | false | Positional: panned/attenuated relative to the primary game camera (which gets a `SpatialListener`). |
| `spatial_scale` | 0.25 | Spatial only: distances are scaled by this (smaller = audible further away). |

Pause pauses all sounds; Stop stops them. Volume and speed edits apply to a playing
sound. Sample sounds: `audio/ambient_loop.ogg` (6 s seamless loop), `audio/coin.ogg`,
`audio/blip.ogg`.

## Animation

### SpriteAnimation — `editor_gameplay::sprite_animation::SpriteAnimation`
Plays frames of the entity's `SpriteRenderer` sheet as a flipbook while the
game plays (a sprite animation clip).

| Field | Default | Meaning |
|-------|---------|---------|
| `fps` | 10 | Frames per second. |
| `first` | 0 | First frame of the clip (sheet index, row by row). |
| `count` | 0 | Frames in the clip; 0 = up to the sheet's last frame. |
| `looping` | true | Start over after the last frame (else stay on it). |

It moves only the drawn frame: after Stop the sprite shows its own `frame`
again and the scene is unchanged. Changing the clip (a script's
`this.set("SpriteAnimation", #{ first: 4, count: 4 })`) starts it from its
first frame.

### Animation — `editor_runtime::property_clip::player::Animation`
Unity's (legacy) Animation component: plays **property clips** (`*.anim.ron`,
made in the Animation window, Window ▸ Animation) on the object and its
children: any field of their components, by curves of keys.

| Field | Default | Meaning |
|-------|---------|---------|
| `clip` | "" | The default clip (`animations/door_open.anim.ron`); drop a clip file on it or pick one. |
| `clips` | [] | More clips a script can play by name (`anim_clip_play("door_close")`). |
| `play_automatically` | true | Play the default clip when the game starts (or the object is spawned). |
| `wrap_mode` | Default | `Default` = each clip's own (Once, Loop, PingPong, ClampForever), or one for every clip. |
| `speed` | 1 | Playback speed. |

`AnimationLive` (read-only) shows the clip playing and its time. The file
format, the blending rule with the Animator and the window are in
[ANIMATION_RIGGING.md](ANIMATION_RIGGING.md#property-clips-and-the-animation-window).

### ModelAnimation — `editor_gameplay::animation::ModelAnimation`
Plays an animation clip of the entity's `GltfModel`.

| Field | Default | Meaning |
|-------|---------|---------|
| `clip` | "" | The clip, a [clip field](#the-clip-field): picked or dropped clips are stored as `"<model path>#<clip name>"` (another model's clip is retargeted); a plain name or index (`"0"`) is a clip of the object's own model. Empty = first clip. |
| `speed` | 1 | Playback speed (negative = backwards). |
| `looped` | true | Repeat forever. |
| `play_on_start` | true | Start when Play starts. |
| `preview` | false | Also play while editing. |

When the model has spawned, the engine finds its `AnimationPlayer`, builds an
`AnimationGraph` from all clips of the file and plays the chosen one. Stopping
puts the model back in its rest pose (transforms and blend shape weights).
Sample: `models/windmill.glb` (clip `Spin`). An FBX model's clips are its
takes; Blender names them `Armature|Run`, and `Run` finds that one too (the
model's Inspector lists the names on its Animation tab and previews each one,
with its Loop Time). A model without clips of its own gets an
`AnimationPlayer` added, so it can play other models' clips.

### Animator — `editor_gameplay::animator::Animator`
Unity's Animator: plays the entity's `GltfModel` as an **Animator Controller**
file says. Use it or `ModelAnimation` on an object, not both.

| Field | Default | Meaning |
|-------|---------|---------|
| `controller` | "" | The Animator Controller file (`*.animator.ron`). |
| `speed` | 1 | Multiplies every state's speed (Unity's `Animator.speed`). |
| `preview` | false | Also run while editing (from the default state, parameters at their defaults). |
| `root_motion` | Off | Unity's **Apply Root Motion**: `Apply` moves the object by the Base Layer clips' root motion while playing; `HandledByScript` gives it to the script instead (see [Root motion](#root-motion)). |
| `root_bone` | "" | The bone whose motion is the root motion (a bone field: its path in the model). Empty: the highest bone the clips move. |

An **Animator Controller** (Assets ▸ Create ▸ Animator Controller; Unity's
`.controller`) holds:

* **Parameters** – Float, Int, Bool or Trigger, each with a default.
* **States** – a name, its **Motion** (the clip, a [clip field](#the-clip-field):
  stored as `"<model path>#<clip name>"`, so the controller plays on any model
  like Unity's; an older plain name or number means the object's own clip), a
  speed and Loop. One is the default state (where it starts). A clip of the
  model the object shows plays directly; an Animator whose states name other
  models' clips starts once they are all retargeted.
* **Transitions** – from a state or **Any State** to a state, with conditions
  on parameters (`Speed > 0.1`, `Grounded is true`, `Jump` trigger set), a
  crossfade time in seconds and an optional **exit time** (Unity's Has Exit
  Time: 1 = the end of the clip; under 1 on a looping clip, that point of a loop).

Every frame Any State transitions are checked first, then the current state's,
top to bottom; the first whose conditions all hold (and whose exit time has
come) is taken and crossfades into its state (the old state's weight goes
to 0 while the new one's goes to 1 over the transition's duration).
No transition is checked while a crossfade runs. A Trigger stays set until a
transition that tests it is taken, which clears it. A transition with neither
conditions nor an exit time is never taken. An Any State transition does not
restart the state that already plays unless *Can Transition To Self* is on.

**The Animator window** (Window ▸ Animator; double-click the file in the
Assets panel; or **Open Animator** on the file's Inspector or on an Animator
component) edits it as a graph, like Unity's Animator window. It shows the
selected object's Animator's controller, else the one opened last.

* States are rounded boxes with their clip in small text; the default state
  is orange, **Entry** green (its arrow points at the default state), **Any
  State** cyan, **Exit** red. A transition is an arrow with its head in the
  middle; two states linked both ways get two arrows side by side, and several
  transitions from one node to the same state share one arrow with a triple head.
* Pan: middle-drag or Alt + left drag. Zoom: the wheel, about the pointer.
  Drag nodes to move them (several when several are selected; one undo step
  per drag); drag on empty space to box-select (Ctrl / Shift adds).
* Right-click empty space: **Create State ▸ Empty / From Clip…** (the clip
  picker: double-click or Enter makes a state that plays the clip). Dropping a
  clip from the Assets panel on the graph (a model's clip, or a model: its
  first clip) makes a state there, as in Unity. Right-click a state: **Make Transition** (a
  line follows the pointer: click the state to go to; Esc or a click on empty
  space cancels), **Set as Layer Default State**, **Rename** (or F2; Enter or
  a mouse press anywhere else keeps the name, Escape cancels), **Delete**
  (or the Delete key, also for a selected arrow). Any State has Make Transition.
* A selected state shows in the Inspector: Name, **Motion** (the
  [clip field](#the-clip-field)), Speed, Loop and its transitions (click one to select
  it). A selected arrow shows each of its transitions: From / To, **Has Exit
  Time**, **Exit Time**, **Transition Duration**, **Can Transition To Self**
  (Any State) and the **Conditions** (parameter, test, value; + Condition, ✖).
* The left panel has the **Parameters** (name, type, default; + adds a Float,
  Int, Bool or Trigger; ☰ moves or removes one) and **Layers** (the Base
  Layer and the layers over it, see [Layers](#animator-layers-and-avatar-masks);
  click one to show and edit its state machine in the graph).
* A state whose Motion is a [blend tree](#blend-trees) reads `Blend Tree (1D)`;
  **double-click** it for the tree view: the tree with lines to its motions
  (each with its weight now as a blue bar), and Unity's preview, a line (1D)
  with the thresholds or a plane (2D) with the motions' positions and the red
  point of the parameters now. Drag the point to try other values (while the
  Animator runs that sets its parameters). The layer name at the top goes
  back; a nested tree opens with a double-click.
* **Live**: while playing, or with the Animator's `preview` on, and the
  window shows that object's Animator, the current state has a blue outline
  and a blue progress bar (how far its clip has played), the transition being
  crossfaded is blue, and the Parameters show the running values. Changing one
  there sets it on that Animator, the same way a script's `anim_set_*` does.
* Node positions are saved in the file (`position` on each state; `graph:
  (entry, any_state, exit)`); a file without them is laid out automatically
  (the default state in the middle, the others around it, never overlapping)
  and keeps that layout once a node is moved.
* A clip is stored as `"<model path>#<clip>"`, e.g.
  `"models/creature_wolf_corrupted.fbx#WolfCorrupted_Rig|run"`, and shown as
  `run (creature_wolf_corrupted.fbx)`: on the corrupted wolf it plays its own
  clip, on another model by bone names (retargeting).

Click the file in the Assets panel to edit it in the Inspector as lists:
parameters, states (the round button marks the default state; each Motion is a
[clip field](#the-clip-field); **Fix N clip names** turns every plain name the
objects' models lack into a reference at once) and
transitions with their conditions; problems (an unknown state, a test that
doesn't fit a parameter) are listed on top. Each finished edit is saved to the file as one undo step and
reaches running Animators at once; editing the file in another program
reloads it too (also while playing: the current state and the parameter
values that still fit are kept). Drop the file on a model object to give it an
Animator. While playing, the Inspector shows each Animator's live state and
parameters (`AnimatorLive`).

```ron
(
    parameters: [(name: "Speed", default: Float(0.0)), (name: "Jump", default: Trigger(false))],
    states: [
        (name: "Idle", clip: "Idle", speed: 1.0, looped: true),
        (name: "Run", clip: "Run", speed: 1.0, looped: true),
        (name: "Jump", clip: "Jump", speed: 1.0, looped: false),
    ],
    default_state: "Idle",
    transitions: [
        (from: State("Idle"), to: "Run", conditions: [(parameter: "Speed", test: Greater(0.1))], duration: 0.15),
        (from: AnyState, to: "Jump", conditions: [(parameter: "Jump", test: IsTrue)], duration: 0.1),
        (from: State("Jump"), to: "Idle", conditions: [], duration: 0.15, exit_time: Some(1.0)),
    ],
)
```

Tests: `IsTrue` / `IsFalse` (Bool; `IsTrue` for a Trigger), `Greater(x)` /
`Less(x)` (Float, Int), `Equals(x)` / `NotEqual(x)` (Int). Scripts drive it
with `anim_set_float`, `anim_set_bool`, `anim_trigger`, `anim_state()`…
([SCRIPTING.md](SCRIPTING.md#animator)). Sample: `animators/character.animator.ron`
(Idle / Run / Jump on Speed, Grounded and a Jump trigger) with
`scripts/character_animator.rhai`, which feeds them from a
`CharacterController3d`.

**From Rust**: the `Animators` system parameter, by the Animator's object:
`set_float(e, "Speed", v)`, `set_int`, `set_bool`, `trigger(e, "Jump")`,
`reset_trigger`, `play(e, state)`, `crossfade(e, state, seconds)`,
`crossfade_in(e, state, seconds, layer)` (a layer by index or name),
`set_layer_weight(e, layer, w)`; reads `state(e)`, `state_time(e)`,
`is_crossfading(e)`, `get(e, "Speed")`, `layer_state` / `layer_weight` /
`layer_time(e, layer)`, `live(e)` (the whole `AnimatorLive`); a read is
`None` until the model and controller have loaded. Sets are
`AnimatorRequest`s applied in `AnimatorSystems::Apply`: a system ordered
`before = AnimatorSystems::Apply` is seen the same frame (else the next).
A mistake (no Animator on the object, a parameter it doesn't have or of
another type, a layer it doesn't have) is an error naming the object and
what it has, once per mistake, and the call does nothing (no `Result` to
handle at every call: Unity's `SetFloat` returns nothing either).

```rust
use engine::prelude::*;

#[system(Update, before = AnimatorSystems::Apply)]
fn feed_animator(actions: Res<InputActions>, mut animators: Animators, heroes: Query<(Entity, &CharacterState)>) {
    for (hero, state) in &heroes {
        let v = state.velocity;
        animators.set_float(hero, "Speed", Vec3::new(v.x, 0.0, v.z).length());
        animators.set_bool(hero, "Grounded", state.grounded);
        if state.grounded && actions.just_pressed("Jump") {
            animators.trigger(hero, "Jump");
        }
        if animators.state(hero) == Some("Jump") { /* in the air */ }
    }
}
```

#### Blend trees
A state's **Motion** is a clip or a **Blend Tree** (Unity's): several clips
played at once, weighted by one or two Float (or Int) parameters. In the
state's Inspector set Motion to *Blend Tree*, then:

* **Blend Type** – **1D** (one parameter; the motions sit on a line at their
  **thresholds**: a value between two neighbours blends those two linearly,
  beyond the ends the end one plays alone), **2D Simple Directional** (two
  parameters; motions are directions, one per direction, one may sit in the
  middle: the point blends the two directions around it and the middle one),
  **2D Freeform Directional** (directions at several speeds, e.g. walk and run
  forward) and **2D Freeform Cartesian** (two parameters that are not a
  direction). The 2D Freeform kinds use Unity's gradient band interpolation.
* **Motions** – each a clip (the [clip field](#the-clip-field)) or a nested
  blend tree, its threshold (1D) or position (2D) and its **time scale**.
  **Automate Thresholds** spreads the thresholds evenly from the smallest to
  the largest; **Compute Positions** puts the motions around a circle (the
  first in the middle, then forward, right, back, left).
  **Compute Thresholds** (1D, Unity's) sets each clip's threshold from its
  [root motion](#root-motion) over one loop: *Speed*, *Velocity X / Y / Z*
  or *Angular Speed (Deg / Rad)*; on a 2D tree **Positions from Root
  Motion** sets each clip's position from *Velocity X / Velocity Z* or
  *Angular Speed / Speed*. Nested trees keep theirs; a clip whose root motion
  is not known yet (its model still loading) is named and nothing changes.
  API: `editor.compute_thresholds`.

The clips of a blend tree play in sync like Unity's: they share one
normalized time, and one loop lasts the clips' lengths (each divided by its
time scale) averaged by their weights. Transitions' exit times and
`anim_state_time()` use that normalized time.

```ron
(name: "Locomotion", clip: "", blend_tree: Some((
    kind: Simple1D,
    parameter: "Speed",
    children: [
        (motion: Clip("models/Fox.glb#Walk"), threshold: 1.0),
        (motion: Clip("models/Fox.glb#Run"), threshold: 4.0, time_scale: 1.2),
    ],
)))
```

#### Animator layers and Avatar Masks
Like Unity's, a controller has **layers**: the **Base Layer** (the top-level
`states` / `transitions` / `default_state`; a file without layers is just
that) and the layers over it, each its own state machine on the same
parameters. A layer has a **weight** (0..1; scripts: `anim_set_layer_weight`),
**Blending** – *Override* (its pose replaces the layers below it by its
weight) or *Additive* (like Unity's: each clip's *change* from its first
frame, its reference pose, is added on top of the layers below by the
layer's weight: a lean clip leans whatever the Base Layer plays; translation
`value - first`, rotation the turn from the first frame in the bone's own
space (`below x first^-1 x value`, Unity's), scale `value - first`) – and an
**Avatar Mask**: the bones it drives. The typical use: legs run on the Base
Layer, the upper body aims or shoots on a masked layer. (An Additive layer
plays copies of its clips keyed with the translation and scale differences,
made once per clip; the turns are made after Bevy posed the bones, each
about the bone's own axes, so they are right however far the pose below is
from the clip's first frame. An Override layer above covers an Additive
one's turn by its weight. Bones the layers below don't turn start from
their rest pose.)

Scripts and the API reach any layer: `anim_play("Wave", "Upper Body")`,
`anim_crossfade("Wave", 0.2, 1)`, `anim_state(1)`, `editor.anim_play {entity,
state, layer}`; Rust game code sends
`AnimatorRequest { entity, command: AnimatorCommand::Play { state, fade, layer: Some(AnimatorLayerRef::Name("Upper Body".into())) } }`.

An **Avatar Mask** (Assets ▸ Create ▸ Avatar Mask, `*.mask.ron`) lists bone
paths (node names from the model's top node down, joined by `/`). Its
Inspector shows a model's nodes as a tree: tick a bone and everything under
it is ticked (as in Unity); All / None; each click is one undo step. In the
Animator window's Layers panel pick the mask, the weight and the blending;
**+** adds a layer, **✖** removes one, and clicking a layer shows its graph.

```ron
layers: [(
    name: "Head",
    weight: 1.0,
    blending: Override,
    mask: "animators/fox_head.mask.ron",
    states: [(name: "Look Around", clip: "models/Fox.glb#Survey")],
    default_state: "Look Around",
    transitions: [],
)],
```

How it plays: the Animator builds its own Bevy `AnimationGraph` for the
controller (rebuilt when the controller or a mask changes): one blend node
per layer with a clip node for each clip of each state, the layers stacked
(`blend(base, layer 1)` or `add(base, layer 1)`, then layer 2 over that...),
each layer's node masked to the bones its mask leaves out (Bevy mask groups,
one per layer, 64 at most). It drives every clip's time itself (so blend
tree clips stay in sync and events fire exactly) and sets each clip's
weight (crossfade x blend tree) every frame.

#### Animation events
A state can have **events** (Unity's AnimationEvent; kept in the controller
per state, like Unity's events in a model's import settings, so a clip of a
read-only model can have them): a **time** (0 = the start of the state's
motion, 1 = its end), a **function** name and an optional **argument** (a
Float, Int or String). In the state's Inspector: **+ Event** (at the playhead
while it plays), a strip with a mark per event and the blue playhead, then
each event's time slider, name and argument.

While the Animator runs, playback passing an event's time fires it once per
loop (a looping state wraps: 0.75 of one loop, then 0.25 of the next; a
state that doesn't loop fires each once; an event at 0 fires when the state
is entered). It goes to the object's script next frame as
`fn on_anim_event(name, arg)` (`arg` is the number or text, `()` without
one; the script on the object with the Animator, like Unity's SendMessage to
its GameObject) and to Rust as the Bevy message
`editor_runtime::animator::AnimationEventFired { entity, layer, state,
function, argument }`. A layer with weight 0 fires none.

#### Root motion
With the Animator's **Root Motion** set to *Apply* (Unity's Apply Root
Motion), the movement the Base Layer's clips give their **root bone** (a
walk that goes forward, a turn on the spot, a jump) moves the object while
playing, and the bone stays with the object instead of walking away from it.
The root bone is the Animator's `root_bone`, else the highest bone the
clips move. Each frame:

* every Base Layer clip playing (a blend tree's, both sides of a crossfade)
  is measured from where its time was to where it is now, from the clip's
  own keys: the root's turn about the up axis, and its move in the facing it
  had (so a curved walk curves). Passing a looping clip's end counts as two
  pieces (to the end, then from the start), so there is no jump at the loop
  point. The clips' motions are weighted like their poses. Only the Base
  Layer moves the object, like Unity's.
* the move goes to the object (its Transform), or, when the object or one
  above it has a **CharacterController3d**, to that controller as this
  frame's velocity along the ground (its height stays the controller's:
  gravity, jumps, steps) and a turn; with a **RigidBody3d**, a dynamic body
  gets it as its velocity along the ground and its spin, a kinematic one as
  its velocity, a static one is moved. (The model is usually a child of the
  controller, as the controller's docs say.)
* the root bone keeps only what is **baked into the pose**. Each state has
  Unity's Bake Into Pose options (state Inspector ▸ *Root Motion*;
  `root_motion: (rotation, position_y, position_xz)` in the file;
  `editor.animator_state {root_motion: {bake_position_y: true}}`):
  **Rotation** (the turn stays in the animation; the object doesn't turn),
  **Position (Y)** (up and down stay: a walk's bob, a jump on a character
  controller) and **Position (XZ)** (the move along the ground stays). What
  is not baked is taken out of the bone (it stays at the clip's first frame)
  and moves the object. They are kept per state (Unity keeps them per clip
  in the model's import settings) so they ship with the controller.

*Handled by Script* (Unity's OnAnimatorMove): nothing moves by itself; the
object's script gets `fn on_animator_move(delta_pos, delta_rot)` each frame
(the move as a world `Vec3`, the turn as Euler degrees, `y` the yaw):
`this.position += delta_pos; this.rotate_y(delta_rot.y);`. Rust game code
reads every frame's move as the message
`editor_runtime::animator::AnimatorMove { animator, receiver, delta_position,
delta_rotation, dt }` (sent in both modes). While editing (the preview) the
model plays in place. The Inspector's live card and `editor.animator_live`
show the root bone and the motion's velocity and turn rate.

**A clip's root motion** shows in the model's Import Settings ▸ Animation
(the clip's *Root Motion*: the bone, the average velocity and turn rate over
one loop, and Unity's loop match lights for rotation, height and position:
green when the clip ends where it starts) and in `editor.root_motion
{model}`.

**Demo**: `scenes/RootMotionDemo.scn.ron` in the sample project: a small
rigged dummy (`models/RootMotionDummy.glb`, made in Blender by
`tools/blender/root_motion_dummy.py`, which regenerates it) whose clips move
its `Root` bone: *Idle* in place, *Walk* 1.4 m/s forward (a clean loop),
*TurnLeft* 90°. Its Animator (`animators/root_motion_dummy.animator.ron`:
Idle ↔ Walk on `Speed`, a `TurnLeft` trigger from any state, back to Idle
when played) has Root Motion *Apply* with `root_bone: "Root"`, and
`scripts/root_motion_walker.rhai` sets the parameters: on Play it walks
three seconds, turns left, walks on, round a square. The object moves only
by the clips' root motion (the Fox's clips walk in place).

#### The live card
While an Animator runs, its **AnimatorLive** card is a table like Unity's
Animator window in Play mode: the parameters (name, type, value; edit them to
drive it: Float / Int fields, a Bool tick, a Trigger button), then per layer
its weight (a bar), state, normalized time and, while crossfading, the state
it leaves and how far the crossfade is (a bar); a blend tree's clips with
their weights as bars; the root motion. `editor.animator_live` returns the
same (and `set` changes parameters).

**Demo**: `animators/fox_blend.animator.ron` (the Fox in
`scenes/prototype_demo.scn.ron` uses it): *Idle* (Survey) and *Locomotion*,
a 1D blend tree Walk (1) / Run (4) on `Speed` with *Footstep* events at 0.25
and 0.75; a *Head* layer playing Survey on `animators/fox_head.mask.ron`
(the neck and the head), so the fox looks around while it walks or runs.

### The clip field
Wherever a clip is chosen (an Animator state's Motion, `ModelAnimation.clip`)
the Inspector shows Unity's object field for an AnimationClip: the clip's name
and its model, `idle  (creature_wolf_corrupted.fbx)`, and the round ☉ button.

* **Drag and drop** a clip from the Assets panel (a model's clip, under the
  model) onto it, or a model file: its first clip. A red outline refuses
  anything else.
* **☉** opens the picker with every clip in the project: the clips of the
  models the clip plays on first (the object's own model; for a controller,
  the models of the objects using it), then every other model file (also
  clips-only files such as `run.anim.glb`) under its name, by path. Type to
  search clips and models, arrow keys move, **Enter** or a double-click picks,
  Esc closes. An FBX not imported yet says so.
* A click shows the clip's model in the Assets panel; right-click: Show in
  Assets, Copy, Clear.
* A picked clip is always stored as a reference, `"<model path>#<clip name>"`,
  also a clip of the object's own model, so a controller works on any model
  (Unity's Motion names one clip asset).
* A plain name (older files) still means the object's own clip. When the
  model has no clip of that name the field warns (`⚠ not a clip of
  creature_wolf.fbx`); when exactly one model in the project has it, **Fix**
  turns it into that model's reference (e.g. a controller made on the
  corrupted wolf, with `WolfCorrupted_Rig|idle`, then put on `creature_wolf`).

`editor.clip_choices` returns the picker's list and each field's text, warning
and fix; `editor.set_state_motion` sets a state's Motion (or applies its fix).

### Clip references and rigs
A clip field (`ModelAnimation.clip`, an Animator state's clip, a script's
`play_animation` clip) can name **any model's clip**, the way the editor
stores every clip it picks:

```
"<model path>#<clip name>"      e.g.  "models/creature_wolf_corrupted.fbx#run"
                                      "models/Fox.glb#Run"
                                      "models/char_boss.fbx#Boss_Rig|walk"
```

The model path is relative to assets/ (an FBX as you see it in the Assets
panel). The clip name is found like an own clip: exact, any case, the part
after the last `|` of an FBX take (`run` finds `WolfCorrupted_Rig|run`), or
its number. A plain name (no `model#`) keeps meaning the object's own clip,
and a `#` after something that is no `.glb` / `.gltf` / `.fbx` path is part
of a plain name. A reference to the model file the object shows (an FBX and
its imported GLB are the same file) plays its own clip directly, nothing
retargeted.

A clip can also live in **its own file**: the model's Animation tab ▸
*Duplicate (make editable)* (or `editor.duplicate_sub_asset`) writes
`<clip>.anim.glb` next to the model, a GLB with the model's node tree (no
meshes) and that one clip, keys copied exactly; reference it like any model
clip (`"models/idle.anim.glb#idle"`). The model's `.rig.ron` is copied along.

The clip is **retargeted** onto the object's model once (a new clip whose
curves drive the target's nodes), cached per (source model, clip, target
model), and plays like an own clip (crossfades, speed, loop). How depends on
the target model's **Rig tab** (Unity's Animation Type), saved in
`<model>.rig.ron` next to the model (`models/creature_wolf.fbx.rig.ron`); the
file ships with the game. No file = Generic.

* **Generic** – nodes match by **name path below the skeleton root**, whatever
  the roots are called: `creature_wolf_corrupted/WolfCorrupted_Rig/Pelvis/Spine1`
  drives `creature_wolf/Wolf_Rig/Pelvis/Spine1`, so the corrupted wolf's takes
  play on the wolf without renaming anything. The skeleton root is found by
  trying the first levels and keeping the pairing that matches the most nodes,
  or set as **Root node** in the Rig tab. A node still without a partner takes
  the source node with the same name when the name is unique in both models.
  Unmatched nodes are left alone (their motion is dropped and listed by
  `editor.retarget_check`). Curves are copied as they are (local transforms),
  like Unity's Generic rig, so the skeletons should have similar proportions.
* **Humanoid** – both models have an **avatar**: human bone (Hips, Spine,
  Chest, Upper Chest, Neck, Head, shoulders, upper / lower arms, hands, upper /
  lower legs, feet, toes; fingers optional) -> node. *Create From This Model*
  maps it from the node names (Mixamo `mixamorig:LeftUpLeg`, Blender / Rigify
  `upper_arm.L` `thigh.R`, Unreal `pelvis` `spine_01` `thigh_l`, 3ds Max
  `Bip01 L UpperArm`; the spine bones between hips and neck become Spine /
  Chest / Upper Chest) until you change it in **Configure…**; *Copy From Other
  Avatar* uses another model's applied avatar. Each frame, every human bone's
  model-space rotation is taken as a change from the source's rest pose and
  applied onto the target bone's rest pose, so bones with other local axes and
  proportions work; the hips also move by the source's hips motion times the
  ratio of the hips heights. The clip is resampled at 60 fps; non-human bones
  (tails, cloth) don't move. Both rest poses should be the same pose (both T-
  or both A-pose) and face the same way. A source without rig settings is
  auto-mapped.
* **None** – the model plays no animation.

**Rig tab** (in a model's Inspector): Animation Type, Root node (Generic),
Avatar Definition with its required-bone count and Configure… (each human
bone with a node list; green = mapped, red = a required bone is missing),
Revert / Apply. Apply saves the file and makes objects playing retargeted
clips set up again. Check a pairing with `editor.retarget_check {source,
clip, target}` (matched and unmatched bones); read or change rig settings
with `editor.model_rig` / `editor.set_model_rig`.

**FBX models in a built game.** Builds ship the generated GLBs, not the FBX
files. The editor keeps `assets/_imported/fbx/index.ron` (FBX path -> import
id) up to date on every import; it ships with the game, so
`"models/wolf.fbx#run"` and the rig settings of an FBX resolve there too.
Shared code: `editor_runtime::retarget` (the editor's clip preview calls
`retarget::clip_for_model`).

## Animation Rigging

IK constraints on a model's animated pose: `TwoBoneIk`, `ChainIk`,
`LookAtIk` and `FootPlacement` (`editor_runtime::ik`). They run while editing
too. See [ANIMATION_RIGGING.md](ANIMATION_RIGGING.md).

## UI objects (GameObject ▸ UI)

Unity-like UI made of scene objects (design: [UI_SYSTEM.md](UI_SYSTEM.md);
code: `crates/game_ui`). A root object with a **UiCanvas**, and under it
objects with a **RectTransform** plus what they show or do. They are
ordinary scene objects (Hierarchy, undo, prefabs, the API) and show in the
Game view while editing too; controls react only while playing.
GameObject ▸ UI ▸ Canvas / Panel / Image / Text / Button / Toggle / Slider /
Input Field / Scrollbar / Scroll View / Dropdown (`editor.spawn` kinds
`ui_canvas` … `ui_dropdown`) makes ready-made ones, a
Canvas first when there is none. `editor.ui_layout` lists every UI object's
rectangle on screen. `scenes/ui_demo.scn.ron` in the sample project is a
settings menu using every control, wired with event lists only (its one
script, `scripts/ui_demo.rhai`, holds the functions they call).
`scenes/UiWorldSpaceDemo.scn.ron` has a world-space canvas (a sign with a
button, a slider and a scrolling list) in front of a game camera.

Editing in the Game view (while not playing), like Unity's Rect tool: a
click selects the topmost UI object under the pointer (Ctrl adds to the
selection, a click on nothing clears it), dragging moves it (a selected
object under the pointer is dragged even when a child such as a button's
text lies on top; every selected UI object moves with it), the eight
handles of the selected one resize it (along its own sides when it is
turned), dragging just outside a corner turns it around its pivot (Shift:
15 degree steps) and dragging the pivot's blue circle moves the pivot (the
rectangle stays; with the Scene bar's handle position on Pivot, Unity's
default). Moving edges and centres snap to the parent's and
siblings' edges and centres within 6 points (a pink guide line shows the
line; hold Alt to place freely). Values are whole canvas pixels; one undo
step per drag. Canvases show their outline. The Game view bar's
**Visualize** toggle draws arrows from each control to where Up / Down /
Left / Right move the keyboard / gamepad focus (`editor.ui_layout
{visualize_navigation: true}` turns it on; its nodes list the same
targets as `navigation`).

| Component | Unity | What it does |
|---|---|---|
| `UiCanvas` | Canvas + Canvas Scaler | `render_mode` ScreenSpace: fills a game camera's view: `camera` by name (Screen Space - Camera), or empty for on top of the game (Screen Space - Overlay: the primary camera with the highest order, which Bevy renders last; two primary cameras sharing that order get a warning). `scale_mode`: ScaleWithScreenSize (`reference_resolution`, `match_width_or_height` 0 = width … 1 = height, blended like Unity) or ConstantPixelSize (`scale_factor`). `sort_order`: higher draws on top. Must be a root object. `render_mode` WorldSpace (Unity's World Space): a rectangle in 3D placed by the object's Transform (it may be a child of any object, e.g. a health bar over a character), `world_size` canvas pixels big with `pixels_per_unit` of them per world unit, facing +Z; its UI is drawn into a texture and clicks reach it through the mouse's ray while playing. The Scene view's gizmo moves it; a click on it selects it. |
| `RectTransform` | RectTransform | `anchor_min` / `anchor_max` (fractions of the parent, y up), `pivot`, `anchored_position`, `size_delta` (the size when the anchors are together; added to their distance when apart), `rotation` (degrees), `scale`; pixels are canvas pixels. The Inspector shows it as Unity's Rect Transform card (instead of Transform): Pos X / Y and Width / Height, or Left / Right / Top / Bottom on a stretched axis, and the anchor presets grid (Shift: also the pivot, Alt: also the position); anchor and pivot edits keep the rectangle in place. UI objects have no 3D gizmo. |
| `UiImage` | Image | `sprite` (image asset; empty = a rectangle of `color`), `color`, `slice_border` (9-slice pixels), `raycast_target` (clicks stop here). |
| `UiText` | Text | `text`, `font` (asset; empty = default), `font_size`, `color`, `alignment` (9 ways), `wrap`. |
| `UiButton` | Button | `interactable`, `normal` / `highlighted` / `pressed` / `disabled_color` tint the object's UiImage. A click while playing calls the object's script `on_click()` and runs `on_click`, a list of actions (below). |
| `UiToggle` | Toggle | `is_on`, `interactable`, `checkmark` (name of the child shown while on). A click flips it, calls `on_value_changed(is_on)` and runs the `on_value_changed` list. |
| `UiSlider` | Slider | `min`, `max`, `value`, `whole_numbers`, `interactable`, `fill` / `handle` (names of the children that follow the value). Dragging calls `on_value_changed(value)` and runs the `on_value_changed` list. |
| `UiInputField` | Input Field | `text`, `placeholder` (grey while empty), `character_limit` (0 = none), `content_type` (Standard, IntegerNumber, DecimalNumber, Alphanumeric), `font_size`, `text_color`, `placeholder_color`, `interactable`; on Bevy's `EditableText` (selection, clipboard, IME). Typing while playing sets `text`, calls `on_value_changed(text)` and runs the `on_value_changed` list; leaving the field (a click anywhere else, as in Unity) calls `on_end_edit(text)` and runs `on_end_edit`. |
| `UiScrollView` | Scroll View (Scroll Rect + Viewport) | `horizontal`, `vertical`, `drag_to_scroll`, `movement_type` (Unrestricted, Elastic: past the ends with a rubber band and back in `elasticity` seconds, Clamped), `inertia` with `deceleration_rate` (the speed kept per second, 0.135), `scroll_sensitivity` (the wheel), `horizontal_scrollbar` / `vertical_scrollbar` (names of UiScrollbars, kept in step both ways) with `*_visibility` (Permanent, AutoHide, AutoHideAndExpandViewport: hidden while there is nothing to scroll, the content taking its room) and `*_spacing`. Clips and scrolls its child ("Content"), which sits at the top, as wide as the view (vertical scrolling) and grows with what it holds, at least its own RectTransform size (Unity's Content Size Fitter). The mouse wheel and dragging scroll it while playing. GameObject ▸ UI ▸ Scroll View makes it with both scrollbars. |
| `UiScrollbar` | Scrollbar | `direction` (LeftToRight, RightToLeft, BottomToTop, TopToBottom), `value` (0..1), `size` (the handle's share of the bar), `number_of_steps` (0 = any value), `interactable`, `handle` (name of the child that slides; its parent is the sliding area). While playing dragging the handle moves it, a press on the track pages one handle length toward the pointer, keys / a gamepad along it step it; a change calls `on_value_changed(value)` and runs the `on_value_changed` list. |
| `UiMask` | Mask / RectMask2D | What is under the object shows only inside its rectangle (clicks too). `show_mask_graphic` off: the object's own image isn't drawn (it still clips). |
| `UiDropdown` | Dropdown | `options` (texts), `value` (the chosen index), `interactable`, `font_size`, `text_color`, `list_color`, `item_highlight_color`, `item_height`. The caption shows the chosen option; while playing a click opens the list over all UI, a click on an option picks it (runs `on_value_changed`, scripts get `on_value_changed(index)`), a click anywhere else closes it (Unity's Blocker). Stop closes an open list. |
| `UiLayoutGroup` | Horizontal / Vertical / Grid Layout Group | `kind`, `padding`, `spacing`, `child_alignment`, `child_force_expand`, `cell_size` and `columns` (grid). The children's anchors are then unused; `size_delta` is their size. |
| `UiNavigation` | Selectable ▸ Navigation | `mode`: Automatic (to the nearest control that way), Horizontal / Vertical (only those ways), None (keys and gamepads neither leave nor reach it), Explicit (`select_on_up`, `select_on_down`, `select_on_left`, `select_on_right` name the controls). On a Button, Toggle, Slider, Scrollbar, Dropdown or Input Field; without it a control is Automatic. A disabled control is never a target. The Game view's Visualize toggle shows the result as arrows. |

Event lists (Unity's On Click () / On Value Changed, no code needed): each
entry is a `target` object (by name; empty = the control itself) and an
`action`: `CallFunction` (`function` of the target's script; toggles and
sliders pass their value), `SetActive` / `SetInactive` / `ToggleActive`
(show or hide it and what is under it), `LoadScene` (`scene`). They run in
order while playing.

Runtime parts (not saved): the canvas's `CanvasScale`, a text's content
node (`UiTextParts` → an editor-only child), a scroll view's
`UiScrollState`, a world-space canvas's `WorldSpaceCanvas` with its texture
camera and rectangle (editor-only children), Bevy's `Node`, `ImageNode`
and widget components. Plain containers and text let clicks through; images
marked `raycast_target` and controls stop them, as in Unity.

## HUD

HUD elements are drawn with Bevy UI over the game camera's view (inside the Game
view in the editor, the whole window in a built game) while the game plays. All
of them (text, bar, image, hit marker) share these placement fields:

| Field | Default | Meaning |
|-------|---------|---------|
| `anchor` | `TopLeft` | `TopLeft`, `TopCenter`, `TopRight`, `CenterLeft`, `Center`, `CenterRight`, `BottomLeft`, `BottomCenter`, `BottomRight`. |
| `offset` | (16, 16) | Anchored: pixels from the anchored edges (x from the left / right edge, y from the top / bottom edge, inward); on a centred axis, from the centre, x right and y up (Unity's anchored position: `Center` with (0, -40) sits 40 px under the middle of the screen). Following: pixels from the object's point on screen (x right, y up). |
| `camera` | "" | Name of the game camera to draw on; empty = primary. |
| `follow` | "" | World object to follow: its name (the first object with it), its id or its Hierarchy ref ("12v0"). The element is centred on its point on screen (name plates, health bars over heads, markers), and hidden while the object is missing or behind the camera. Empty = anchored. A script points it at one entity with `set("HudText", #{ follow: other })`. |
| `world_offset` | (0, 0, 0) | Following: world units added to the object's position before it goes on screen: (0, 2.2, 0) puts a bar over the head of a character whose origin is at its feet (no empty child needed). |

Hiding the entity (`Visibility::Hidden`, or `this.visible = false` in a script)
hides the element. The shared placement lives in `crates/gameplay/src/hud/mod.rs`
(`HudElement` trait); each kind only builds its own content node.

While playing, each element is a bevy_ui node named "<object> (HUD)" with a
`HudRoot` whose `owner` is the HUD object (the object gets a `HudUi<T>`
naming its root). The Hierarchy lists these UI roots after the scene
objects (like any bevy_ui node, see below), and `editor.find {component:
"HudRoot"}` finds them.

### HudText — `editor_gameplay::hud::HudText`
Text on the screen: score, title, hints, a name plate.

| Field | Default | Meaning |
|-------|---------|---------|
| `text` | "Text" | The text (`\n` for new lines). |
| `font_size` | 24 | Logical pixels. |
| `color` | white | |
| `shadow` | true | Drop shadow. |

Scripts change it with `set_text("Name", text)`.

### HudBar — `editor_gameplay::hud::HudBar`
A bar on the screen: health, stamina, progress, loading.

| Field | Default | Meaning |
|-------|---------|---------|
| `value` | 1 | How full, 0..1 (filled from the left). |
| `size` | (200, 16) | Logical pixels. |
| `fill` | red | |
| `background` | black, 60 % | |

Scripts change it with `set_bar("Name", hp / max_hp)`. A health bar over an
enemy: `follow: "Goblin"`, `world_offset: (0, 2.2, 0)`, `size: (80, 8)`.

**From Rust**: the `Hud` system parameter is `set_text` / `set_bar` with
the same rules (an object's name, every object with that name, or an
`Entity`; nothing changes when the text or value is already shown; no such
HUD element is an error, once). With the entity at hand the component edit
is as short: `texts.get_mut(e)?.text = ..` on a `Query<&mut HudText>`.

```rust
#[system(Update)]
fn show_score(mut hud: Hud, score: Res<Score>) {
    if score.is_changed() {
        hud.set_text("Score", format!("Coins: {}", score.coins));
        hud.set_bar("Health", score.health / score.max_health);
    }
}
```

### HudImage — `editor_gameplay::hud::HudImage`
An image on the screen: icon, crosshair, portrait, key prompt.

| Field | Default | Meaning |
|-------|---------|---------|
| `image` | "" | Asset path (`ui/heart.png`). Empty = a plain rectangle of `color`. |
| `size` | (64, 64) | Logical pixels; (0, 0) = the image's own size. |
| `color` | white | Tint. |

### HudHitMarker — `editor_gameplay::hud::HudHitMarker`
An X of four short ticks round the crosshair, hidden until a hit flashes it; it
then fades out over `duration`. Defaults to `anchor: Center`, `offset: (0, 0)`.

| Field | Default | Meaning |
|-------|---------|---------|
| `size` | 9 | Length of each tick, logical pixels. |
| `thickness` | 2 | Width of each tick. |
| `gap` | 5 | From the centre to where each tick starts. |
| `color` | white | Its colour (a flash can ask for another, e.g. red for a critical hit). |
| `duration` | 0.25 | Seconds it shows after a hit, fading out. |

Game code: `MessageWriter<ShowHitMarker>` with `ShowHitMarker::all()` (every
marker), `ShowHitMarker { marker: Some(entity), color: None }`, or
`.with_color(red)`. Scripts: `hit_marker()`, `hit_marker("Name")`,
`emit("hit_marker", #{ color: [1.0, 0.2, 0.2] })`.

### Floating text (damage numbers): `FloatingText`
A message, not a component: text at a world point that rises (`rise` pixels,
fast then slowing) and fades out over the second half of `duration` (Unity has
no built-in; this is the usual world-space Canvas text). Game code:
`MessageWriter<FloatingText>` with
`FloatingText::new(point, "25").with_color(orange).with_font_size(32.0)`
(defaults: white, 26 px, 0.8 s, 50 px, the primary camera). Scripts:
`floating_text(position, text)` or `floating_text(position, text, #{ color: vec3(1.0, 0.4, 0.1), size: 32.0, duration: 0.8, rise: 50.0 })`.
Each one is a bevy_ui node "Floating text (HUD)" with a `FloatingTextUi`,
despawned when it ends (and on Stop).

## Effects

### ParticleSystem — `editor_runtime::particles::ParticleSystem`
Unity's Particle System: CPU particles drawn as quads in **one mesh with one
material per system** (one draw call, no entity per particle), with Unity's
modules (Main, Emission, Shape, Velocity / Limit Velocity / Force / Color /
Size / Rotation over Lifetime, Inherit Velocity, Color / Size by Speed,
External Forces, Noise, Collision, Sub Emitters, Texture Sheet Animation,
Lights, Trails, Renderer with mesh particles). The selected system plays in
the Scene view while editing (its emitter shape outlined). GameObject ▸
Effects ▸ Particle System and Effects ▸ Particle Presets (Fire, Smoke,
Sparks, Explosion, Muzzle Flash, Dust Impact, Magic Swirl, Firework, Torch,
Debris). Everything about it: [EFFECTS.md](EFFECTS.md#particle-system).

**From Rust**: the `Particles` system parameter: `emit(e, count)` (the
Rhai `emit("burst", #{ target, count })`), `play`, `pause`, `stop(e,
clear)`, `restart`, `clear`, `alive(e)`, `is_playing(e)`.

```rust
#[system(Update)]
fn sparkle(mut particles: Particles, sparkles: Query<Entity, With<Sparkle>>, keys: Res<ButtonInput<KeyCode>>) {
    if keys.just_pressed(KeyCode::Space) {
        for e in &sparkles {
            particles.emit(e, 40);
        }
    }
}
```

### ParticleSystemForceField — `editor_runtime::particles::ParticleSystemForceField`
Unity's Particle System Force Field: a sphere, hemisphere, cylinder or box
(Start / End Range) that pushes (`direction`), pulls (`gravity`, `gravity_focus`),
swirls (`rotation_speed`, `rotation_attraction`) and slows (`drag`) the
particles of systems whose External Forces module is on; `layer` for that
module's Layer Mask filter. GameObject ▸ Effects ▸ Particle System Force
Field; its volume shows in the Scene view while selected. See
[EFFECTS.md](EFFECTS.md#external-forces-and-force-fields).

**The older `ParticleEmitter`** (`editor_gameplay::particles::ParticleEmitter`:
`rate`, `lifetime`, `start_size`…) still loads from older scenes and
prefabs: it turns into the equivalent `ParticleSystem` when it is added
(gravity becomes Force over Lifetime, drag Limit Velocity, start / end size
and colour Size / Color over Lifetime), and saving writes the new component.
Add Component no longer offers it.

### LineRenderer — `editor_runtime::effects::line::LineRenderer`
A ribbon through a list of points (Unity's LineRenderer), shown while
editing and playing: `points`, `use_world_space`, `looped`, `width`
(start / end or a curve), `color` (start / end or a gradient), `alignment`
(`View` faces the camera, `TransformZ`), `texture_mode`, `material` (a
material file; empty: unlit white). Edit Points on its card edits the
points in the Scene view. GameObject ▸ Effects ▸ Line. See
[EFFECTS.md](EFFECTS.md#linerenderer).

### TrailRenderer — `editor_runtime::effects::trail::TrailRenderer`
A ribbon behind a moving object (Unity's TrailRenderer): `time` (seconds a
point lives), `min_vertex_distance`, `width` and `color` over the trail,
`emitting`, `alignment`, `texture_mode`, `material`. GameObject ▸ Effects ▸
Trail. See [EFFECTS.md](EFFECTS.md#trailrenderer).

## Gameplay

### Lifetime — `editor_gameplay::spawning::Lifetime`
| Field | Default | Meaning |
|-------|---------|---------|
| `seconds` | 5 | Despawns the entity (and its children) after this much play time. On an object from an `ObjectPool` it releases it to the pool instead (and counts from zero when it is taken again). |

### ObjectPool — `editor_runtime::instantiate::ObjectPool`
Reusable objects (Unity's `ObjectPool<T>`): scripts take them with
`find("Bullet Pool").pool_get(pos)` and give them back with
`b.pool_release()`; Rust games with `ObjectPools`. Released objects are
hidden and kept, not despawned. See [EFFECTS.md](EFFECTS.md#objectpool).

| Field | Default | Meaning |
|-------|---------|---------|
| `prefab` | "" | What the pool makes: a primitive name, a model or a prefab. |
| `prewarm` | 10 | Objects made (hidden) when Play starts. |
| `max_size` | 100 | Released objects kept; more are despawned. |

### Spawner — `editor_gameplay::spawning::Spawner`
Spawns objects at the entity's position while playing (they are removed on Stop).

| Field | Default | Meaning |
|-------|---------|---------|
| `prefab` | "sphere" | A primitive name (`cube`, `sphere`, `capsule`…), a model (`models/crate.glb`) or a prefab scene (`prefabs/coin.scn.ron`, copied whole: its root goes to the spawn point, turned by the spawner). Made by the same code as Rust's and scripts' instantiate. |
| `interval` | 1 | Seconds between spawns. |
| `count` | 0 | Total to spawn (0 = no limit). |
| `spawn_on_start` | true | Spawn one immediately. |
| `random_radius` | 0 | Random offset around the spawner. |
| `velocity` | 0 | Initial velocity (adds a `Mover`). |
| `lifetime` | 5 | Adds a `Lifetime` (0 = live forever). |
| `color` | light grey | Colour of spawned primitives. |
| `scale` | 1 | Uniform scale of spawned objects. |
| `name` | "" | Name of spawned objects (scripts: `find_all(name)`); empty = automatic. |

## Script events

Scripts send events that these components react to:

| Script call | Effect |
|-------------|--------|
| `set_text("Score", "Coins: 3")` | Sets the `HudText` of the entity named `Score`. |
| `set_bar("HpBar", 0.5)` | Sets how full the `HudBar` of the entity named `HpBar` is (0..1). |
| `floating_text(pos, "25")` / `emit("floating_text", #{ position: [x, y, z], text: "25", color: [1, 0.4, 0.1], size: 32, duration: 0.8, rise: 50 })` | A damage number at a world point. |
| `hit_marker()` / `hit_marker("Name")` / `emit("hit_marker", #{ target: "Name", color: [1, 0.2, 0.2] })` | Flash `HudHitMarker`s (every one, or by name / entity). |
| `camera_impulse(1.0, 0.3)` / `emit("camera_impulse", #{ strength: 1.0, duration: 0.3, position: [x, y, z] })` | Shake the listening cameras (`CameraEffects.impulse_gain`); with a position it falls off with distance. |
| `generate_impulse("Name")` / `generate_impulse(this)` | Fire the `CameraImpulseSource` on that object at its position. |
| `camera_aim(true)`, `camera_look(dir)`, `camera_face(dir)`, `camera_reset()` | Steer every `ThirdPersonCamera` (aim mode, look / face a direction, back to its start); they become `editor_runtime::camera_rig::CameraRigRequest`s. |
| `play_sound("audio/coin.ogg")` / `emit("play_sound", #{ path: "audio/coin.ogg", volume: 0.5 })` | One-shot sound. |
| `play_clip_at_point("audio/boom.ogg", pos, 0.8)` | One-shot positional sound at a point (Unity's `AudioSource.PlayClipAtPoint`). |
| `emit("play_audio", "Name")` / `emit("stop_audio", "Name")` | (Re)start / stop an `AudioSource3d`. |
| `emit("play_animation", "Name")` / `emit("play_animation", #{ target: "Name", clip: "Spin" })` / `emit("stop_animation", "Name")` | Control a `ModelAnimation`. |
| `emit("burst", #{ target: "Name", count: 40 })` | Emit particles at once. |
| `emit("set_emitting", #{ target: "Name", on: false })` | Turn continuous emission on/off. |

A target is a name (every object with it) or one entity: `this`, a `find(..)`
or `instantiate(..)` result. `emit("burst", #{ target: this, count: 20 })`
sparks only the enemy that was hit, `set_bar(this, hp / max_hp)` updates only
its own health bar, `emit("play_audio", this)` plays its own sound. In the
event data an entity is `{"entity": id}` (`gameplay::EventTarget` resolves both).

## Demo

`scenes/gameplay_demo.scn.ron` uses all of the above: a game camera with bloom and
linear fog, an animated windmill, a campfire (additive fire + alpha smoke + point
light), an ambient sound loop, HUD title / score / timer / hint, a coin spawner and
`scripts/gameplay_demo.rhai`, which catches falling coins, updates the score with
`set_text`, plays a chime and fires a sparkle burst.
