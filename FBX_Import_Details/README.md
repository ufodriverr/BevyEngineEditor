# FBX import for BevyEngineEditor

Design and implementation handoff · 6 November 2026 · Bevy 0.19.1 · checkout based on 122c983

**Recommendation.** Make FBX a first-class authoring asset. Decode it with ufbx in the editor and headless build tooling, produce a self-contained GLB, and let Bevy load that artifact through the existing GltfModel and ModelAnimation paths. Users select, place, preview, and reimport the FBX. Packaged players load GLB assets.

Ship static meshes first as an internal milestone. Public FBX support should include generic skinning, skeletal and node animation, and ordinary animated blend shapes. Use Unity as the reference for the model asset workflow, settings, preview, sub-assets, and reimport. Treat humanoid retargeting as a separate animation feature.

- [Conversion guide for transforms, meshes, materials, rigs, clips, and morphs](CONVERSION.md)
- [Local Blender, Unity, and Rust measurements, reproduction commands, and validation matrix](VALIDATION.md)

## Why this fits the editor

| Surface | Verified in this checkout | Implementation |
| --- | --- | --- |
| Asset discovery | The browser's model icon, is_model, and double-click path recognize GLB/glTF. The remote asset list already labels FBX and OBJ as models. | Recognize FBX case-insensitively, show import status and source settings, and filter generated artifacts from the browser, search, and remote list. [Assets panel](../crates/editor/src/ui/assets.rs) · [Remote list](../crates/editor/src/remote_world/assets.rs) |
| Placement | Viewport drops and Assets placement reach spawn_asset. Hierarchy drops reach drop_asset_on. The editor.spawn RPC also constructs SpawnKind::Model directly. | Route all three through a shared source-to-artifact resolver. Use the source stem as the default object name. Return a pending or failed status without creating a blank scene entity. Keep the usual selection, transform, parent, and undo behavior. [Project operations](../crates/editor/src/project_ops.rs) · [Remote spawn](../crates/editor/src/remote_core.rs) · [Spawn implementation](../crates/editor/src/ops.rs) |
| Persistence | Reflected GltfModel stores path and scene. sync_models loads a WorldAssetRoot through GltfAssetLabel::Scene. Scene serialization treats spawned model descendants as generated. Picking and prefab operations recognize GltfModel. | Save the generated asset-relative GLB path and scene 0. Keep FBX metadata in the editor's import index. Existing scene and prefab schemas can represent imported models. [Component](../crates/runtime/src/components.rs) · [Runtime sync](../crates/runtime/src/sync.rs) · [Scene serialization](../crates/runtime/src/scene.rs) |
| Animation | ModelAnimation uses Gltf.animations and named_animations, then attaches a graph to the first descendant AnimationPlayer. Its reset captures descendant transforms. | Emit one real glTF root node so animated targets share a player. Add a morph rest-weight snapshot and reset for Stop and Play transitions. Exercise load order and WorldInstanceReady on reimport. [Animation implementation](../crates/gameplay/src/animation.rs) |
| Inspector and preview | Asset inspection and the current 3D preview cover other asset types, including materials. | Add an FBX Inspector and an isolated preview instance of the same WorldAsset as the placed model. Add framing and clip scrub controls. [Asset inspector](../crates/editor/src/ui/inspector/asset_view.rs) · [Preview implementation](../crates/editor/src/asset_preview.rs) |
| Build and player | build_game copies the asset tree. The player points Bevy's AssetPlugin at project assets. The standalone editor enables the Bevy file watcher. | Prepare required artifacts before editor startup scene load and packaging. Include generated GLBs and exclude authoring sources and sidecars for FBX in packaged output. Exercise clean and repeat builds. [Build implementation](../crates/editor/src/project_ops.rs) · [Player](../crates/player/src/lib.rs) · [Editor app](../crates/editor_app/src/lib.rs) |

The existing editor.import_project captures an attached running game's world. Its mesh_to_glb helper writes a single mesh and is a reference for GLB framing and buffer alignment. Put FBX conversion in a separate model_import module with a scene writer. An arbitrary GltfModel path or gameplay spawner path can bypass editor placement. Use the generated path there initially, and add a portable alias index if raw FBX references are later required in player code. [Attached-world import](../crates/editor/src/import/mod.rs) · [Single-mesh writer](../crates/editor/src/import/glb.rs) · [Gameplay spawner](../crates/gameplay/src/spawning.rs)

## Decoder and output choice

| Option | Fit |
| --- | --- |
| **ufbx via its Rust bindings** | Focused scene decoder with polygon-corner indexing, transform conversion options, skin clusters, morph shapes, animation evaluation and baking, and controls for external I/O and allocations. The local Rust probe compiled and ran ufbx 0.11.5, which bundles ufbx C 0.23.1. Pin the reviewed version and lockfile, retain package notices, and verify the C toolchain on supported hosts. Godot provides an engine implementation to study. [ufbx docs](https://ufbx.github.io/) · [Rust bindings](https://docs.rs/ufbx/0.11.5/ufbx/) · [Godot importer source](https://github.com/godotengine/godot/blob/4.3/modules/fbx/fbx_document.cpp) · [Godot import policy](https://github.com/godotengine/godot-docs/blob/master/tutorials/assets_pipeline/importing_3d_scenes/available_formats.rst) |
| Assimp or OpenFBX | Both can be evaluated against the same corpus if a specific ufbx limitation emerges. Assimp is especially relevant if a broader format strategy justifies its C++ dependency and separate compatibility work. [Assimp](https://github.com/assimp/assimp) · [OpenFBX](https://github.com/nem0/OpenFBX) |
| Autodesk SDK or FBX2glTF | Useful as a separate comparison tool if a troublesome file needs another reference. Autodesk documents SDK distribution conditions. Godot's FBX2glTF fork is no longer actively maintained and its prebuilt binary includes proprietary SDK code. [Autodesk SDK](https://help.autodesk.com/cloudhelp/2020/ENU/FBX-Developer-Help/files/welcome_to_the_fbx_sdk/FBX_Developer_Help_welcome_to_the_fbx_sdk_what_is_autodesk_fbx_technology_html.html) · [FBX2glTF](https://github.com/godotengine/FBX2glTF) |
| Blender conversion | Useful for generating fixtures, comparison, and a user-invoked recovery workflow. A required Blender subprocess would couple the importer and CI to an external application and exporter behavior. [Blender FBX source tree](https://projects.blender.org/blender/blender/src/branch/main/scripts/addons_core/io_scene_fbx) |

A native Bevy FBX AssetLoader could expose custom sub-assets, but would need its own integration for scene handles, clip discovery, materials, reload, and player packaging. GLB already carries the proposed release's render and animation data. Keep FBX-specific metadata outside it. Revisit the output format if a required feature cannot survive the GLB and pinned Bevy path. [glTF 2.0 specification](https://github.com/KhronosGroup/glTF/blob/main/specification/2.0/Specification.adoc) · [Bevy 0.19.1 loader](https://docs.rs/crate/bevy_gltf/0.19.1/source/src/loader/mod.rs)

## Asset identity, import settings, and reimport

Proposed disk layout

~~~text
assets/models/robot.fbx                     authoring source
assets/models/robot.fbx.import.ron          versioned settings and stable ID
assets/_imported/fbx/<id>/model.glb         generated runtime artifact
<project>/.cache/fbx/<id>/                  fingerprint, dependencies, report, staging
~~~

- **Identity.** Allocate an ID once and persist it beside the source. Move the sidecar with the FBX during rename or relocation. Existing scenes still point at the same artifact. Detect duplicate IDs before either source can publish and provide an explicit new identity for the copy. Mark deleted sources as missing. Keep the last good artifact until references and cleanup have been handled. Support explicit relinking if the sidecar was left behind.
- **Settings.** Start with file units on, positive scale multiplier 1, automatic axes with a validated override, preserved hierarchy, imported normals where available, generated tangents as needed, embedded and relative textures, and switches for animation and blend shapes. Add per-take ranges, sample rate, and material remaps as those pipelines land. Apply persists settings and queues import. Revert reloads the saved settings.
- **Fingerprint.** Hash source bytes, normalized settings, converter and output schema versions, and dependency records with project-relative paths and content hashes or a missing marker. Record missing candidates so a later texture addition can trigger recovery. Use timestamps and file events to schedule work. Verify cache hits by content and sort dependency and sub-asset records deterministically.
- **Queue.** Share a bounded queue between discovery, Apply/Reimport, source and dependency changes, and headless builds. Distinguish pending, running, ready, ready with warnings, and failed. Show when an older artifact is active after a failure. Deduplicate by project and asset ID. Check generation, project identity, and input fingerprint before publication so older jobs cannot overwrite newer work.
- **Publication.** Validate a staged GLB before making it visible. Stage on the same volume and use platform-tested atomic replacement of the stable path. Test sharing violations and retries on Windows. Write metadata atomically and record the artifact digest so a mismatch after interruption is detectable. Keep last good bytes on parse, conversion, and validation failure. Retain a rollback copy until the newly published model loads, or define an explicit recovery state if Bevy rejects it. Keep staging outside the asset tree and coalesce watcher events with any explicit AssetServer reload. Verify loaded instances and animation graphs refresh together.
- **Startup and builds.** Version sources and sidecars. Treat generated artifacts as rebuildable. Run headless import preparation or an editor startup gate before loading scenes on a clean checkout. Build preparation should fail with source-specific diagnostics when required output is missing or stale. A directly launched player needs prepared assets present. In packaged output, copy ready artifacts and handle stale files left by a previous build into the same destination.
- **Sub-assets.** Start with stable whole-model placement. Numeric GLB sub-asset indices can change when source data is reordered. Before offering persistent references to mesh slots, materials, or clips, keep an ID-to-output mapping. Prefer source IDs when they survive re-export and detect ambiguities in fallback matching by type, hierarchy, and slot. Preserve authored clip names for display and assign deterministic unique names for Bevy's name lookup.

## What to copy from Unity's workflow

| Unity reference | BevyEngineEditor proposal |
| --- | --- |
| **Model** exposes file units, scale, axis conversion, hierarchy, normals/tangents, blend shapes, and optional scene data. | Show dimensions, axes, units, hierarchy, render settings, and generated asset counts in the FBX Inspector. |
| **Rig** distinguishes Generic and Humanoid and exposes skin weight settings. | Show a generic skeleton, joint and influence counts, missing binds, and pruning warnings. Plan avatar mapping separately. |
| **Animation** offers takes, named clip ranges, resampling, loop settings, and preview. | Show takes and clips with duration and source FPS. Scrub the same clips that ModelAnimation will play in the scene. |
| **Materials** exposes material naming, remapping, and extraction. | Show slots and resolved texture dependencies. Expose extraction and remaps when stable slot IDs and project material assets can round-trip through preview and build. |
| **AssetDatabase** exposes the model and generated sub-assets. | Preview the scene, parts, and clips. Publish stable identities before accepting persistent per-part references. |

[Unity Model](https://docs.unity.com/en-us/engine/6000.0/manual/assets-and-media/asset-types/models/importing/fbximporter-model) · [Unity Rig](https://docs.unity.com/en-us/engine/6000.0/manual/assets-and-media/asset-types/models/importing/fbximporter-rig) · [Unity Animation](https://docs.unity.com/en-us/engine/6000.0/manual/assets-and-media/asset-types/models/importing/class-animation-clip) · [Unity Materials](https://docs.unity.com/en-us/engine/6000.0/manual/assets-and-media/asset-types/models/importing/fbximporter-materials) · [Public ModelImporter bindings](https://github.com/Unity-Technologies/UnityCsReference/blob/master/Modules/AssetPipelineEditor/Public/ModelImporting/ModelImporter.bindings.cs)

## Implementation order and release gates

| Milestone | Work | Done when |
| --- | --- | --- |
| **A. Static vertical slice** | ufbx conversion job, GLB scene writer, stable ID, manual reimport, shared UI/RPC resolver. | A source with a parent and two material primitives previews, places in viewport and hierarchy, survives save/reopen, and renders in a packaged player. Existing GLB and glTF still pass their checks. |
| **B. Production static imports** | Textures, material mapping, settings, reports, background discovery and reimport, cold-cache startup, headless prepare. | Embedded and relative textures work. Source and texture edits refresh multiple instances. Failure retains the last good artifact. Rename, duplicate IDs, project switch, and repeat builds are covered. |
| **C. Public FBX support** | Generic skinning, clips, ordinary blend shapes, morph animation reset, preview, and end-to-end validation. | Bind and animated vertices match sampled references within tolerance. The same clip drives bones and morphs through Bevy, with independent playback in two instances across reimport and Play/Stop. Representative Blender, Maya/Max, and licensed real-world assets pass before advertising exporter coverage. |
| **D. Compatibility expansion** | Animation-only linking, root motion extraction, material remap/extraction, intermediate morphs, additional exporter variants. Evaluate cameras, lights, LODs, constraints, and retargeting separately. | Each feature has a fixture, an observable acceptance metric, and an actionable diagnostic for unsupported variants. |

Start with the two [reproducible fixtures](VALIDATION.md) and the stable generated GLB path. Keep decoder warnings visible from the first milestone. Confirm hierarchy, winding, unit scale, reimport, and packaged playback alongside visual appearance.
