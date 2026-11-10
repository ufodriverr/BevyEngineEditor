# FBX validation and local observations

[Architecture and delivery plan](README.md) · [Conversion guide](CONVERSION.md)

## What ran on this PC

- **Blender 5.2.2 LTS**, build d13f752e3b9c. Generated two binary FBX 7400 files and reimported equivalent exports using the installed Python FBX importer. The installed import_fbx.py exposes pivot and pre/post rotation processing, layer material and UV readers, shape import, animation actions, and cluster TransformLink handling.
- **Unity 6000.0.59f2**, batch mode in a scratch project. Imported both files and inspected settings, hierarchy, meshes, materials, clip bindings, and persistent object IDs through the public editor APIs. Used all four combinations of Preserve Hierarchy and Bake Axis Conversion, followed by a forced synchronous reimport with both enabled. Sampled the playable hinge clip.
- **Rust and ufbx on Windows.** Compiled and ran ufbx 0.11.5 with its bundled C decoder 0.23.1 in an isolated Cargo package. Read the two files used by Unity plus three ASCII fixtures from upstream. Triangulated faces, measured normalized world extents, inspected skin and blend deformers, and baked takes.

These runs establish behavior on the fixtures and verify the decoder dependency on this Windows host. The GLB writer, Bevy playback, texture remapping, and packaged-player behavior are release checks for the future implementation. Unity's native importer was observed through its outputs and public API.

## Synthetic fixtures

| Fixture | Blender round-trip | Unity | ufbx |
| --- | --- | --- | --- |
| **StaticWedge.fbx** | FixtureRoot empty and Wedge mesh. Four vertices and four triangles, Red and Blue materials, source-oriented dimensions 2 × 1 × 3. | Twelve render vertices and two submeshes. Mesh-local bounds size 2 × 1 × 3. Preserve Hierarchy determines whether FixtureRoot appears. | Four control points, twelve polygon corners, four triangles, two node material slots, Y-up world size 2 × 3 × 1. |
| **Hinge.fbx** | HingeRig with Lower and Upper bones. HingeStrip has six vertices, two quads and Basis/Flare. Blender makes separate rig and shape-key actions, both spanning frames 2–26 with its default import offset. | Eight render vertices, one submesh, two bind poses, and one blend shape. Playable Scene clip lasts 1.0000 s at 24 fps and includes blendShape.Flare. The hidden preview clip reports 1.0417 s. | Six control points, eight corners, four triangles, two clusters, at most two influences per point, Flare channel. The Scene take spans 0.0417–1.0417 s and produced three baked node records and two animated element records. Y-up undeformed world size is 0.5 × 2 × 0. |

Blender dimensions, Unity mesh-local bounds, and ufbx world-space extents describe different spaces. Unity reported hinge mesh bounds with width 0.8 while the neutral base strip measures 0.5. The authored Flare moves each top edge out by 0.15. For automated comparisons, transform selected vertices into one explicitly named coordinate space and use the same clip time.

Unity's fresh settings for these inputs reported Generic rig, scale 1, file units enabled, imported normals, calculated Mikk tangents, resampled curves, blend shapes on, and Standard skin weights. Bake Axis Conversion and Preserve Hierarchy were off initially. The controlled matrix used the same StaticWedge source and metadata ID throughout.

| Preserve hierarchy | Bake axes | Where the wedge's parent rotation appeared | Wedge local translation |
| --- | --- | --- | --- |
| Off | Off | Imported asset root, −90° about X | (−1, 2, 3) |
| On | Off | Source FixtureRoot child, −90° about X | (−1, 2, 3) |
| Off | On | Imported asset root, +90° about X | (1, 2, −3) |
| On | On | Source FixtureRoot child, +90° about X | (1, 2, −3) |

The asset GUID and the observed mesh, material, and clip local IDs held across these settings and forced reimport. Unity stored the asset GUID and importer settings in the adjacent .meta file. Identity after an arbitrary re-export or rename remains outside this probe.

| Unity clip sample | Upper local angle from first pose | Flare weight on Unity's 0–100 scale |
| --- | ---: | ---: |
| 0.0000 s | 0.000° | 0.000 |
| 0.5000 s | 59.649° | 99.786 |
| 1.0000 s | 0.000° | 0.000 |

The same values appeared in all four settings combinations and on forced reimport. The generator authored 60° and 100% at its midpoint key. Record the difference when using Unity as a comparison oracle.

## ASCII decoder spot checks

The same Rust probe read the following upstream files with no decoder warnings. Source metadata reported 0.01 m per source unit for all three. Extents were measured after conversion to meters.

| Fixture | Observed with ufbx 0.11.5 |
| --- | --- |
| [Maya advanced skinned pivot, ASCII 7700](https://github.com/ufbx/ufbx/blob/5955c5c0b042ac2dc6f32955ab206aaec0620cfc/data/maya_advanced_skinned_pivot_7700_ascii.fbx) | 36 triangles, three joints, up to three influences, and three baked nodes. Converted world extents 0.04 × 0.01 × 0.01 m. |
| [Maya intermediate blend shapes, ASCII 7500](https://github.com/ufbx/ufbx/blob/5955c5c0b042ac2dc6f32955ab206aaec0620cfc/data/maya_blend_inbetween_7500_ascii.fbx) | 48 triangles and two named blend channels. The take produced animated elements without transform-node records. Checking only for transform tracks would miss this take. |
| [3ds Max transformed skin, ASCII 6100](https://github.com/ufbx/ufbx/blob/5955c5c0b042ac2dc6f32955ab206aaec0620cfc/data/max_transformed_skin_6100_ascii.fbx) | 176 triangles, five joints, up to two influences, and four baked transform-node records. The output graph includes an unnamed mesh node. |

Run end-to-end comparisons before claiming these FBX versions or deformation behaviors. Preserve provenance and check reuse terms before adding third-party models to the repository. [Pinned upstream corpus](https://github.com/ufbx/ufbx/tree/5955c5c0b042ac2dc6f32955ab206aaec0620cfc/data)

## Reproduce the probes

Run from the repository root in PowerShell. These commands create a scratch Unity project, fixtures, and Cargo package under the Windows temp directory. Use the listed app builds or record substitutions. Unity batch mode needs an active editor license. The Rust probe needs a C compiler discoverable by Cargo's cc build dependency.

~~~powershell
$probes = Join-Path (Get-Location).Path 'FBX_Import_Details/probes'
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('bevy-fbx-study-' + [guid]::NewGuid().ToString('N'))
$folders = @($scratch, "$scratch/Assets", "$scratch/Assets/Editor",
             "$scratch/Packages", "$scratch/ProjectSettings", "$scratch/rust/src")
New-Item -ItemType Directory -Force -Path $folders | Out-Null
Set-Content "$scratch/ProjectSettings/ProjectVersion.txt" 'm_EditorVersion: 6000.0.59f2'
Set-Content "$scratch/Packages/manifest.json" '{"dependencies":{"com.unity.modules.animation":"1.0.0"}}'

$blender = 'C:/Program Files/Blender Foundation/Blender 5.2/blender.exe'
& $blender --background --factory-startup --python-exit-code 1 --python "$probes/make_fixtures.py" -- "$scratch/Assets"
if ($LASTEXITCODE -ne 0) { throw "Blender exited with $LASTEXITCODE" }

Copy-Item "$probes/UnityModelProbe.cs" "$scratch/Assets/Editor"
$unity = 'C:/Program Files/Unity/Hub/Editor/6000.0.59f2/Editor/Unity.exe'
$unityArgs = '-batchmode -nographics -quit -projectPath "{0}" -executeMethod UnityModelProbe.Run -logFile "{0}/unity.log"' -f $scratch
$run = Start-Process -FilePath $unity -ArgumentList $unityArgs -WindowStyle Hidden -Wait -PassThru
if ($run.ExitCode -ne 0) { throw "Unity exited with $($run.ExitCode). See $scratch/unity.log" }
Get-Content "$scratch/fbx-probe.txt"

Copy-Item "$probes/ufbx_probe.rs" "$scratch/rust/src/main.rs"
@('[package]', 'name = "bevy-fbx-research-probe"', 'version = "0.0.0"',
  'edition = "2024"', '[dependencies]', 'ufbx = "=0.11.5"') |
    Set-Content "$scratch/rust/Cargo.toml"
cargo run --manifest-path "$scratch/rust/Cargo.toml" -- "$scratch/Assets/StaticWedge.fbx" "$scratch/Assets/Hinge.fbx"
~~~

[Blender fixture generator](probes/make_fixtures.py) · [Unity AssetDatabase probe](probes/UnityModelProbe.cs) · [Rust decoder probe](probes/ufbx_probe.rs)

## Acceptance matrix for implementation

| Area | Fixture or scenario | Assert |
| --- | --- | --- |
| Scale and axes | Asymmetric XYZ markers in equivalent centimeter and meter files. Include Y-up, Z-up, and a left-handed basis. | Mesh, node, and skeleton dimensions match normalized meters. Forward matches the editor convention. The mesh stays front-facing under expected reflections. |
| Hierarchy | Empty socket, geometry-only pivot, child nodes, nested nonuniform scales, and duplicate names. | Matrices and positions match the decoder reference. Geometry offset leaves ordinary children unchanged. Animated targets remain distinct. |
| Static rendering | Concave polygon, hard and smooth seams, two UV sets, two materials, vertex colors, and shared geometry with different material bindings. | Area and winding are correct. Slot assignments, normals, UVs and colors survive. Render a labeled texture and directional normal map. |
| Textures and PBR | Embedded image, relative image, moved/missing/ambiguous path, alpha test, emissive, and metallic/roughness. | Lookup is deterministic and failures are visible. Channel and color-space mapping match the Bevy render. Dependency edits refresh affected assets. |
| Skin | Hinge, translated skinned mesh and joint parent, Maya/Max pivot fixtures, excessive influences, and a bad joint. | Bind and animated vertices agree at start, middle, end and between keys. Measure maximum and RMS world positional error. Verify joint/weight limits and diagnostics. |
| Clips | Nonzero source start, multiple takes, mixed bone and morph targets, discrete transitions, duplicate names, and multiple roots. | Durations and endpoints match ranges. One player per scene instance drives all targets. Name selection is deterministic. Stop and Play/Stop restore transforms and morph weights. |
| Morphs | Hinge Flare, seams, multi-material shape mesh, morph-only take, and intermediate target. | Deltas reach each primitive and seam vertex. Instances have independent weights. Unsupported intermediate behavior gets a diagnostic until implemented. |
| Reimport | Unchanged input, changed settings, edited texture, malformed source, rapid edits, rename with sidecar, duplicate ID, interrupted write, and project switch. | Unchanged input is a cache hit. Newest valid input wins. Last good artifact survives failure. Scene paths survive rename. Jobs from closed projects cannot publish. |
| Editor and packaging | Browse, inspect, preview, drop in viewport and hierarchy, spawn via RPC, undo/redo, save/reopen, headless prepare, and launch a clean package. | Model and clips work across entry points. Generated GLBs are present. The player runs without source FBX. Existing GLB/glTF cases pass. |
| Invalid input and limits | Truncation, deep hierarchy, oversized images and curves, invalid indices, traversal, UNC, and symlink/junction. | Import fails within configured resource caps. Path escapes perform no external reads. Existing instances survive a failed reimport. |

Use deterministic structural and numeric checks before image comparisons. For the small fixtures, start with 1 mm maximum world-space vertex error and 0.1° angular error against ufbx evaluated in the chosen basis. Set a separate tolerance for Unity comparisons after accounting for its measured resampling differences. Run Khronos validation on the generated structure and the pinned Bevy loader/player for actual behavior. Add user-provided or licensed production assets across target exporters before declaring broad compatibility. [Khronos glTF Validator](https://github.com/KhronosGroup/glTF-Validator)
