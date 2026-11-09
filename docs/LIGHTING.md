# Lighting: sky, ambient light, reflections, reflection probes

Unity's Lighting window, skyboxes and reflection probes, on Bevy 0.19's
image-based lighting (`Skybox`, `EnvironmentMapLight`, `LightProbe`,
`GeneratedEnvironmentMapLight`).

* **Window ▸ Rendering ▸ Lighting** edits the open scene's lighting.
* **GameObject ▸ Light ▸ Reflection Probe** adds a probe.
* The Scene view's bar has a **Skybox** toggle (Unity's Scene view effects).
* API: `editor.lighting` (read / change), `editor.lighting_bake` (Generate
  Lighting). Scripts: `probe_render(probe)`.

## Where the settings live

Each scene's `Environment` component (one Environment object per scene,
saved with it) holds Unity's per-scene lighting settings. The Lighting window
is a view of it (an edit there is an undo step like an Inspector edit), and the
Inspector shows the same fields with an **Open Lighting Window** button.

| Field | Unity | Meaning |
|-------|-------|---------|
| `sky.kind` | Skybox Material | `None` (the background is `clear_color`), `Procedural`, `Cubemap`, `Panoramic`, `SixSided` |
| `sky.procedural` | Skybox/Procedural | `sun_disk` (None / Simple / HighQuality), `sun_size` 0..1, `sun_size_convergence` 1..10, `atmosphere_thickness` 0..5, `sky_tint`, `ground`, `exposure` 0..8 (Unity's defaults) |
| `sky.texture` | Cubemap / Panoramic texture | Cubemap: a cube file with six layers (`.ktx2`). Panoramic: a 2:1 latitude-longitude image (`.hdr`, `.png`, `.jpg`); its middle column faces +X, as in Unity |
| `sky.faces` | 6 Sided | `front` (-Z, where a Bevy camera looks), `back` (+Z), `left` (+X), `right` (-X), `up`, `down`: Unity's names and image orientation |
| `sky.tint`, `sky.exposure`, `sky.rotation` | Tint, Exposure, Rotation | Texture skies: colour multiplier (white = as is), brightness, degrees round the up axis |
| `clear_color` | Camera Solid Color | Background without a sky |
| `sun` | Sun Source | A directional light's name; empty = the brightest directional light. The procedural sky scatters its light and draws its disk |
| `ambient_source` | Environment Lighting Source | `Skybox` (the sky's light × `ambient_intensity`), `Gradient` (`ambient_gradient` sky / equator / ground × `ambient_brightness`), `Color` (`ambient_color` × `ambient_brightness`, Bevy's flat ambient light) |
| `reflections.source` | Environment Reflections Source | `Skybox` (the sky, filtered) or `Custom` (`reflections.cubemap`: an already filtered cube `.ktx2`, e.g. a baked probe) |
| `reflections.resolution` | Resolution | Face size of the filtered sky, 16..1024 (default 128) |
| `reflections.intensity` | Intensity Multiplier | Reflection strength |

Scenes saved before these fields existed load with no sky and the flat
ambient colour, so they look as before; a new Environment (a new scene,
GameObject ▸ Environment) gets Unity's defaults: the procedural sky lighting
the scene.

**Fog** stays on the camera: Bevy's `DistanceFog` is per camera and
scenes already keep it in `CameraEffects` (`fog`, `fog_color`, `fog_start`,
`fog_end`, `fog_density`, `fog_sun_color`). The Lighting window's Fog section
selects the primary camera rather than keeping a second copy.

## How the sky lights the scene

`editor_runtime::lighting` (`crates/runtime/src/lighting/`):

1. **Explicit triggers only.** The Environment changed (an edit, undo, a scene
   load), it was removed, a sky texture finished loading or changed on disk,
   for a procedural sky the sun moved, changed colour or was renamed (so a
   script that turns the sun is a time of day), or someone asked with
   `RegenerateEnvironment` (Generate Lighting, `editor.lighting {regenerate}`).
   Nothing is recomputed per frame.
2. **A worker thread** makes the maps (`generate`): the sky as a cube map
   (the procedural sky is Unity's shader evaluated per texel, 256² per face;
   a panorama or six images are resampled; a cube file is read layer by
   layer), then its filtered versions (`filter.rs`): a GGX mip chain for
   reflections (level `m` = perceptual roughness `m / (levels - 1)`, which is
   how Bevy picks the level) and a 32² irradiance cube from its spherical
   harmonics for ambient light. A Gradient ambient becomes an irradiance cube
   the same way. Its state is one enum (`Idle` / `Waiting` for textures /
   `Running`, with "again" when the settings changed meanwhile).
3. **Every camera with an `EnvironmentView`** gets `Skybox` and
   `EnvironmentMapLight`. Game cameras get one when they are added; the
   editor's Scene view camera has one whose `skybox` is the Scene view's
   Skybox toggle (the light applies either way, as in Unity).
4. The flat `GlobalAmbientLight` is on only for the Color source (the other
   sources light through the environment map).

**Units.** Map texels are radiance / `LUMINANCE_UNIT` (1000 cd/m²) and are
shown with that brightness / intensity, so 1.0 in a sky texture or Unity's
procedural sky shows as about white at Bevy's default exposure (EV100 9.7,
`CameraEffects::exposure_ev100`), as in Unity. A Gradient's colours are
scaled by `ambient_brightness` (cd/m²) like the Color source.

**Cube conventions** (`cubemap.rs`, tested): wgpu's layers are +X, -X, +Y,
-Y, +Z, -Z and Bevy's shaders sample with z negated, so layer 4 holds world
-Z. A camera `looking_to(FACE_FORWARD[i], FACE_UP[i])` with a 90° field of
view renders exactly layer `i`.

## Reflection probes

`ReflectionProbe` (`editor_runtime::lighting::probe::ReflectionProbe`,
GameObject ▸ Light ▸ Reflection Probe, `editor.spawn {kind:
"reflection_probe"}`):

| Field | Default | Meaning |
|-------|---------|---------|
| `mode` | Baked | `Baked` (rendered by a bake, saved) or `Realtime` (rendered while the game runs) |
| `refresh` | OnAwake | Realtime: `OnAwake` (when it appears and when Play starts), `EveryFrame` (continuously while playing), `ViaScripting` (`probe_render(probe)`) |
| `time_slicing` | false | Every Frame: one face per frame |
| `size`, `offset` | 10 m, 0 | The box it lights and its centre (the object's scale and rotation apply too); it captures from the object's position |
| `blend_distance` | 1 m | Fade-in inside the box (Bevy's light probe falloff) |
| `intensity` | 1 | Brightness |
| `box_projection` | false | Parallax-corrected reflections on the box's walls (rooms) |
| `resolution` | R128 | Face size of the capture |
| `near`, `far` | 0.3, 1000 | Capture clip planes |
| `baked`, `baked_diffuse` | empty | Written by the bake: the files it loads |

The Scene view draws each probe's box (yellow when selected, with the inner
box where it is at full strength) and its capture point.

**Baking** (Generate Lighting in the Lighting window, Bake on the probe's
Inspector card, `editor.lighting_bake`): six cameras render from the probe's
position into Rgba16Float images (exposure set so a pixel is a map value,
`capture_ev100`; no tonemapping), the images are read back
(`bevy::render::gpu_readback`), and the capture is taken once the render
world reports no shader compiling for a few frames and two read-backs of
each face in a row match (Bevy sends no event when a new view's shaders are
ready; after 120 frames it is taken anyway and marked `unsettled`). A worker
thread filters it (GGX mips + irradiance) and writes:

```
assets/lighting/<scene>/probe_<n>.ktx2          reflection cube, Rgba16Float, roughness mips
assets/lighting/<scene>/probe_<n>_diffuse.ktx2  irradiance cube, 32²
```

`<scene>` is the scene file's name (`Untitled` for an unsaved scene). A probe
baked before keeps its number; a new one (or a duplicate sharing a file) takes
the lowest free one. The probe's `baked` / `baked_diffuse` then name the
files (one undo step) and Bevy loads them; built games ship and load them
like any asset. The KTX2 files are uncompressed Rgba16Float with a proper
Data Format Descriptor, so other KTX tools read them too, and they can serve
as a `Custom` environment reflection.

**Realtime** probes use the same capture, put into a cube image that Bevy
filters on the GPU every frame (`GeneratedEnvironmentMapLight`, which needs
compute shaders). They render in the editor too when added or edited.

**How Bevy uses them**: each probe is a runtime child (`ProbeVolume`,
`EditorOnly`, never saved) with `LightProbe` scaled to the box. Inside a
box, objects take reflections (and diffuse light) from the probe instead of
the sky; overlapping boxes blend by their falloff. Bevy has no probe
Importance. More than one probe per view needs binding arrays (desktop GPUs
have them); without, Bevy uses only the sky's map.

## Not done

* Light Probes (Bevy's `IrradianceVolume`): left out until the reflection
  probes have been used for a while; Bevy's volume needs a 3D texture of
  ambient cubes that a bake would have to fill.
* Bevy's physically based `Atmosphere`: the procedural sky is Unity's
  instead, so settings and looks match Unity.
* Unity's Lightmaps, Mixed lighting, Bounces and Compression: no lightmapper.
* Sky textures in compressed formats (BC6H...) can't be read on the CPU;
  use an uncompressed `.ktx2`, `.hdr` or `.png`.
