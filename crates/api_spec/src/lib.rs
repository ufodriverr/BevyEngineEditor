//! Single source of truth for the editor's `editor.*` remote API.
//!
//! The editor serves these methods over the Bevy Remote Protocol (JSON-RPC 2.0
//! over HTTP, default `http://127.0.0.1:15702`). The MCP server
//! (`bevy-editor-mcp`) turns every entry of [`METHODS`] into an MCP tool, using
//! [`MethodSpec::help`] as the tool description and [`MethodSpec::params_schema`]
//! as its input schema, so keep both written for an LLM reader.
//!
//! Conventions shared by all methods:
//! - **Entity references** are a numeric id (Bevy `Entity::to_bits`, a u64), a
//!   name like `"Cube"`, or a path like `"Parent/Child"`.
//! - **Vectors** are `[x, y, z]`.
//! - **Rotations** are Euler angles in degrees `[x, y, z]` (pitch, yaw, roll),
//!   applied in YXZ order.
//! - **Colors** are `"#rrggbb"`, a CSS name (`"red"`), or `[r, g, b(, a)]` in 0..1.
//! - **Component values** use Bevy's reflect JSON format (`Vec3` = `[x, y, z]`,
//!   `Quat` = `[x, y, z, w]`, `Color` = `{"Srgba": {"red": .., "green": .., "blue": .., "alpha": ..}}`,
//!   enums = `{"Variant": {...}}` or `"Variant"`).
//!
//! This crate has no dependencies so the editor, the MCP server and tools can
//! all share it.

/// One `editor.*` method.
#[derive(Debug, Clone, Copy)]
pub struct MethodSpec {
    /// JSON-RPC method name, e.g. `"editor.spawn"`.
    pub name: &'static str,
    /// Short description written for an LLM (used as the MCP tool description).
    pub help: &'static str,
    /// JSON Schema (an object schema) for the `params` object, as a JSON string.
    pub params_schema: &'static str,
    /// The method changes the scene (the editor records one undo step for it).
    pub mutates: bool,
}

/// Look up a method by its JSON-RPC name.
pub fn find(name: &str) -> Option<&'static MethodSpec> {
    METHODS.iter().find(|m| m.name == name)
}

/// MCP tool name for a method: `editor.spawn` -> `editor_spawn`.
pub fn tool_name(method: &str) -> String {
    method.replace('.', "_")
}

/// Look up a method by its MCP tool name (`editor_spawn`).
pub fn find_by_tool_name(tool: &str) -> Option<&'static MethodSpec> {
    METHODS.iter().find(|m| tool_name(m.name) == tool)
}

/// The method list as a Markdown table (`| Method | Scene | Description |`).
/// `docs/LLM_CONTROL.md` embeds this table; a unit test keeps them in sync.
pub fn methods_markdown() -> String {
    let mut out = String::from("| Method | Changes scene | Description |\n|---|---|---|\n");
    for m in METHODS {
        let help = m.help.replace('|', "\\|").replace('\n', " ");
        out.push_str(&format!("| `{}` | {} | {} |\n", m.name, if m.mutates { "yes" } else { "" }, help));
    }
    out
}

// ---------------------------------------------------------------------------
// Schema building blocks (compile-time string concatenation).
// Descriptions must not contain double quotes or backslashes; a unit test
// parses every schema.
// ---------------------------------------------------------------------------

macro_rules! string {
    ($d:literal) => {
        concat!(r#"{"type":"string","description":""#, $d, r#""}"#)
    };
}
macro_rules! boolean {
    ($d:literal) => {
        concat!(r#"{"type":"boolean","description":""#, $d, r#""}"#)
    };
}
macro_rules! integer {
    ($d:literal) => {
        concat!(r#"{"type":"integer","minimum":0,"description":""#, $d, r#""}"#)
    };
}
macro_rules! number {
    ($d:literal) => {
        concat!(r#"{"type":"number","description":""#, $d, r#""}"#)
    };
}
macro_rules! any {
    ($d:literal) => {
        concat!(r#"{"description":""#, $d, r#""}"#)
    };
}
macro_rules! entity {
    ($d:literal) => {
        concat!(
            r#"{"type":["integer","string"],"description":"Entity: numeric id, name (e.g. 'Cube') or path ('Parent/Child'). "#,
            $d,
            r#""}"#
        )
    };
}
macro_rules! entities {
    ($d:literal) => {
        concat!(
            r#"{"type":"array","items":{"type":["integer","string"]},"description":"Entities: numeric ids, names or 'Parent/Child' paths. "#,
            $d,
            r#""}"#
        )
    };
}
macro_rules! vec3 {
    ($d:literal) => {
        concat!(r#"{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3,"description":""#, $d, r#""}"#)
    };
}
macro_rules! vec2 {
    ($d:literal) => {
        concat!(r#"{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2,"description":""#, $d, r#""}"#)
    };
}
macro_rules! vec3_or_entity {
    ($d:literal) => {
        concat!(r#"{"type":["array","integer","string"],"items":{"type":"number"},"description":""#, $d, r#""}"#)
    };
}
macro_rules! color {
    ($d:literal) => {
        concat!(
            r#"{"type":["string","array"],"items":{"type":"number"},"minItems":3,"maxItems":4,"description":"Color: '#rrggbb', a CSS name ('red', 'skyblue') or [r, g, b(, a)] in 0..1. "#,
            $d,
            r#""}"#
        )
    };
}
macro_rules! enumeration {
    ($d:literal, [$($v:literal),+ $(,)?]) => {
        concat!(r#"{"type":"string","enum":["#, enumeration!(@list $($v),+), r#"],"description":""#, $d, r#""}"#)
    };
    (@list $v0:literal $(, $v:literal)*) => {
        concat!("\"", $v0, "\"" $(, ",\"", $v, "\"")*)
    };
}
macro_rules! props {
    ($k:literal : $v:expr $(, $kk:literal : $vv:expr)* $(,)?) => {
        concat!("\"", $k, "\":", $v $(, ",\"", $kk, "\":", $vv)*)
    };
}
/// `schema!({ "key": <schema>, ... }, required: ["key", ...])` or `schema!()` (no params).
macro_rules! schema {
    () => {
        r#"{"type":"object","properties":{}}"#
    };
    ({ $($p:tt)* } $(, required: [$r0:literal $(, $r:literal)*])? $(,)?) => {
        concat!(
            r#"{"type":"object","properties":{"#,
            props!($($p)*),
            "}"
            $(, ",\"required\":[\"", $r0, "\"" $(, ",\"", $r, "\"")*, "]")?,
            "}"
        )
    };
}

// ---------------------------------------------------------------------------
// The API
// ---------------------------------------------------------------------------

pub static METHODS: &[MethodSpec] = &[
    // --- Status ------------------------------------------------------------
    MethodSpec {
        name: "editor.help",
        help: "List every editor.* method with its description and whether it changes the scene.",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.info",
        help: "Editor status: mode, project dir, open scene path, unsaved changes, play state, current view, \
               selection, editor camera pose and undo/redo depth. While playing, `running_scene` is the scene the \
               game runs (a script's load_scene switches it; Stop returns to the open scene). Call this first to \
               orient yourself.",
        params_schema: schema!(),
        mutates: false,
    },
    // --- Inspecting the scene ---------------------------------------------------
    MethodSpec {
        name: "editor.scene_tree",
        help: "The scene hierarchy as a nested tree: {entities: [{id, name, components?, children: [...]}], count, \
               total, truncated}. By default only scene entities (what gets saved) are listed; all=true adds \
               engine/editor entities (and the contents of loaded models).",
        params_schema: schema!({
            "all": boolean!("Also include non-scene entities (engine, editor UI, cameras the editor owns). Default false."),
            "max_entities": integer!("Stop after this many entities (default 1000); the result says if it was truncated."),
            "components": boolean!("Include each entity's component short names (only saved scene components unless all=true). Default false."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.find",
        help: "Find scene entities by name substring (case-insensitive) and/or by component type. Returns [{id, name, \
               path}]. Without a component, only scene objects (a Transform or a bevy_ui node: what the Hierarchy \
               shows) unless all is true; with one, any entity that has it (e.g. component 'HudRoot' while playing lists \
               the HUD's UI nodes, whose HudRoot.owner is the HUD object).",
        params_schema: schema!({
            "name": string!("Case-insensitive substring of the entity name."),
            "component": string!("Only entities with this component (short name like 'PointLight' or full type path)."),
            "tag": string!("Only objects with this tag (the Inspector's Tag; 'Untagged' = none set)."),
            "all": boolean!("Also entities that are not scene objects: windows, observers and other bookkeeping (the Hierarchy's All toggle)."),
            "limit": integer!("Maximum results (default 100)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.entity",
        help: "Everything about one entity: id, name, parent, children and its components as [{type, short, reflected, \
               value}]. value is the component in Bevy reflect JSON, the same format editor.set_component accepts \
               (null if the type is not reflected). An object loaded from a file with components this editor can't make \
               (a game's types, from a scene made in that game's editor) also lists them in missing: [{type, short, reason, \
               note, ron}]; they are kept and saved back unchanged.",
        params_schema: schema!({ "entity": entity!("The entity to inspect.") }, required: ["entity"]),
        mutates: false,
    },
    // --- Creating / deleting ----------------------------------------------------
    MethodSpec {
        name: "editor.spawn",
        help: "Spawn a new entity in the scene and select it. Mesh kinds (cube, sphere, plane, cylinder, capsule, cone, \
               torus) get their own StandardMaterial; color sets its base color (or the light color for lights). \
               kind=model loads a glTF scene from path (an .fbx loads the GLB it is imported to). environment adds sky/ambient lighting. kind=sprite is a 2D \
               SpriteRenderer (path = its image, color = its tint, size in world units; drawn by 2D cameras), \
               camera_2d a 2D game camera. kind=prefab places an instance of the prefab file at path (its overrides \
               are tracked; see editor.prefab_overrides). UI kinds (GameObject ▸ UI) make ready-made UI objects: \
               ui_canvas, ui_panel, ui_image, ui_text, ui_button, ui_toggle, ui_slider, ui_input_field, ui_scrollbar, ui_scroll_view, ui_dropdown; they go under parent when it \
               is a canvas or inside one, else under the first canvas (one is made when there is none). \
               components ({ComponentName: value}, short names or type paths, values as editor.set_component takes \
               them) are added or set in the same undo step, so one call makes a whole object (a fighter: controller, \
               brain, collider...). from and to (points or objects) stretch the new object between them like \
               editor.place_between (with thickness, width, anchor). When a component or the placement fails, the new \
               object is removed again and the call fails. Returns {id, name} (plus components and placed when given).",
        params_schema: schema!({
            "kind": enumeration!("What to spawn.", [
                "cube", "sphere", "plane", "cylinder", "capsule", "cone", "torus", "empty",
                "directional_light", "point_light", "spot_light", "camera", "camera_2d", "environment", "model", "sprite",
                "prefab", "ui_canvas", "ui_panel", "ui_image", "ui_text", "ui_button", "ui_toggle", "ui_slider",
                "ui_input_field", "ui_scrollbar", "ui_scroll_view", "ui_dropdown", "spline"
            ]),
            "name": string!("Entity name (default: derived from kind)."),
            "position": vec3!("Local position [x, y, z] (default [0, 0, 0])."),
            "rotation": vec3!("Euler degrees [pitch, yaw, roll], applied YXZ."),
            "scale": r#"{"type":["array","number"],"items":{"type":"number"},"description":"[x, y, z], or one number for uniform scale."}"#,
            "parent": entity!("Parent entity (default: scene root)."),
            "color": color!("Base color for meshes, light color for lights."),
            "path": string!("kind=model: glTF/GLB/FBX path relative to the project's assets/ folder, e.g. 'models/tree.glb' (an FBX is imported to a generated GLB first, like a drop in the Scene view); kind=sprite: its image, e.g. 'sprites/ship.png'; kind=prefab: the prefab file, e.g. 'prefabs/Lamp.scn.ron'."),
            "size": vec2!("kind=sprite: size in world units [w, h] (default: the image's size in pixels, or a square a fifth of the 2D view)."),
            "select": boolean!("Select the new entity (default true)."),
            "components": r#"{"type":"object","description":"Components to add or set on the new object: {name: value}, name a short name ('Collider3d') or type path, value as editor.set_component takes it (fields you leave out keep their defaults)."}"#,
            "from": vec3_or_entity!("Stretch the object from this point (or object) ... (see editor.place_between)."),
            "to": vec3_or_entity!("... to this point (or object)."),
            "thickness": number!("With from/to: its size along its up axis, world units (default: as it is)."),
            "width": number!("With from/to: its size across, world units (default: as it is)."),
            "anchor": enumeration!("With from/to: center puts its middle on the line (a beam), top its top face (a ramp you walk up). Default center.", ["center", "top"]),
        }, required: ["kind"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.delete",
        help: "Delete entities together with all their children. Pass entity or entities. Returns {deleted: count}.",
        params_schema: schema!({
            "entity": entity!("One entity to delete."),
            "entities": entities!("Several entities to delete."),
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.create_prefab",
        help: "Save an entity and its children as a prefab file (path, or assets/prefabs/<Name>.scn.ron with a unique \
               name) and replace it with an instance of that prefab, like dragging it into Unity's Project window. \
               Undoable. Returns {path, instance: {id, name}}. Place more copies with editor.spawn kind=prefab path=<path>.",
        params_schema: schema!({
            "entity": entity!("The root of the object tree to turn into a prefab."),
            "path": string!("File for the prefab, relative to assets/, e.g. 'prefabs/Hero_Warden.scn.ron' (.scn.ron is added when missing; it must not exist yet)."),
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.unpack_prefab",
        help: "Turn a prefab instance into ordinary objects of the scene, saved with it (later prefab changes no \
               longer reach them). completely=true is Unity's Unpack Completely: prefab instances inside it (nested \
               prefabs, a variant's base) are unpacked too; the result's 'instances' counts them. \
               The prefab's root object takes the instance's place, name and transform, so the id \
               changes. Undoable. Returns {unpacked: {id, name}, instances}.",
        params_schema: schema!({
            "entity": entity!("The prefab instance (an entity with a Prefab component)."),
            "completely": boolean!("Also unpack every prefab instance inside it (Unity's Unpack Completely). Default false."),
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.prefab_overrides",
        help: "A prefab instance's overrides, like Unity's: changes made to the objects inside the instance (any edit: \
               set_component, set_transform, set_material, the Inspector, the gizmo) are saved with the scene as \
               overrides and re-applied whenever the prefab spawns. They are stored per property (Unity's): moving \
               an object overrides Transform.translation only, so later prefab changes to its rotation still \
               arrive; components that are one value (Name, Visibility), added and removed components are whole. \
               Objects added under the instance's objects (spawn with a parent inside it, also under a nested \
               prefab's or a variant's base's objects) and deleted prefab objects are overrides too. action=list \
               (default) returns {instance, prefab, overrides: [{object, component, field, kind, removed, value, \
               prefab_value}], apply_targets: [{target, file, label}], added_objects: [{entity, under}], \
               removed_objects: [path]} (object / under = path below the instance, e.g. 'Lamp/Bulb'; field = the \
               property, e.g. 'translation', empty for a whole component; kind = property, component, \
               added_component or removed_component; value and prefab_value as RON, Unity's diff; apply_targets = \
               where editor.prefab_apply_override can write them: 'prefab' (the part's own prefab) and, for a part \
               of a nested prefab or a variant's base, 'outer'). revert drops them all (back to the prefab: added \
               objects go, deleted ones return); revert with 'component' (and 'object', or a part as 'entity') \
               reverts that component of that part, with 'field' too just that property; revert with 'object' = a \
               path in removed_objects brings that deleted object back. apply writes the instance, added objects \
               included, into the prefab file so every instance gets the changes (prefabs with one root object; \
               for an instance of a variant its overrides go into the variant file). Revert and apply are \
               undoable. Model instances (a GltfModel object, like Unity's model prefab instance) work the same \
               way: renaming a node, moving it, hiding it, adding or removing components on it are overrides saved \
               with the model object (paths start below the model, e.g. 'Armature/Hips'; the result's 'model' is \
               its file); apply is not available for models.",
        params_schema: schema!({
            "entity": entity!("The prefab instance or model, or any object inside it."),
            "action": enumeration!("What to do (default list).", ["list", "revert", "apply"]),
            "object": string!("revert one component: the part's path below the instance, e.g. 'Armature/Hips' (default: the part given as entity); or a deleted object's path (from removed_objects) to bring it back."),
            "component": string!("revert one component: its short name or type path, e.g. 'Name', 'Transform', 'Collider3d'."),
            "field": string!("revert one property of that component: its name or reflect path, e.g. 'translation', 'settings.radius' (as overrides list it)."),
        }, required: ["entity"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.prefab_replace",
        help: "Unity's Replace Prefab Asset: a prefab instance spawns another prefab file instead, keeping its \
               name, place, overrides (those whose object paths exist in the new prefab apply; the others drop out) \
               and the objects added to it. Undoable. Returns {instance: {id, name}, prefab: the new file}.",
        params_schema: schema!({
            "entity": entity!("The prefab instance."),
            "path": string!("The prefab file to use, relative to assets/, e.g. 'prefabs/Lamp Variant.scn.ron'."),
        }, required: ["entity", "path"]),
        mutates: true,
    },
    // --- Prefab Mode and Prefab Variants ------------------------------------------
    MethodSpec {
        name: "editor.prefab_open",
        help: "Open a prefab file in Prefab Mode (Unity's): only the prefab's objects are shown and edited, with \
               their own undo history; the scene is put away exactly as it was (unsaved changes, selection, camera, \
               undo history, entity ids) until editor.prefab_close. While a prefab is open, every object and \
               component method (spawn, set_component, delete, scene_tree, find, undo...) works on the prefab's \
               objects, and save_scene saves the prefab. Opening a nested prefab from inside Prefab Mode goes one \
               level deeper (a breadcrumb: Scene > Lamp > Bulb). Play, open_scene and new_scene leave Prefab Mode \
               first. Pass instance (a prefab instance) instead of or with path to open In Context, like Unity's \
               Open on an instance: the rest of the scene stays drawn around the prefab (not listed, not \
               selectable, not saved with the prefab), the prefab shown at the instance's place; \
               editor.prefab_stage context_mode sets how it is drawn. Returns the same as editor.prefab_stage.",
        params_schema: schema!({
            "path": string!("The prefab file relative to assets/, e.g. 'prefabs/Lamp.scn.ron' (default with instance: its prefab)."),
            "instance": entity!("Open In Context at this prefab instance (Unity's Open from an instance)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.prefab_close",
        help: "Leave Prefab Mode one level (all=true: back to the scene). With Auto Save on (the default) the prefab \
               is saved; with it off and unsaved changes pass save=true (write the prefab file) or save=false (drop \
               the changes). The scene comes back as it was, and every instance of the prefab spawns again from the \
               file, keeping its own overrides. Returns the same as editor.prefab_stage.",
        params_schema: schema!({
            "save": boolean!("Write the prefab's unsaved changes (true) or drop them (false). Needed only when Auto Save is off and there are unsaved changes."),
            "all": boolean!("Leave every open prefab level, back to the scene (default false: one level)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.prefab_stage",
        help: "Where edits go: {context: 'scene' | 'prefab', prefab: the shown prefab file, stack: [{path, name, \
               in_context}] (outermost first), breadcrumb: [scene name, prefab names...], dirty: unsaved prefab \
               changes, auto_save, in_context: the shown prefab was opened In Context, context_mode, scene: the \
               scene file}. Pass auto_save to switch Prefab Mode's Auto Save (on writes the prefab after every \
               edit, as in Unity), context_mode to set how the scene around a prefab open In Context is drawn \
               (Unity's Context: normal, gray, hidden).",
        params_schema: schema!({
            "auto_save": boolean!("Switch Auto Save on or off (on also saves unsaved changes now)."),
            "context_mode": enumeration!("How the scene around a prefab open In Context is drawn.", ["normal", "gray", "hidden"]),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.prefab_save",
        help: "Write the prefab open in Prefab Mode to its file (Prefab Mode's Save button). Returns \
               editor.prefab_stage plus {saved: path}.",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.prefab_create_variant",
        help: "Make a Prefab Variant (Unity's): a prefab file based on another prefab plus overrides. Its only root \
               object is an instance of the base carrying the variant's overrides (the format of instance \
               overrides), so instances of the variant spawn the base, then the variant's overrides, then their \
               own; changes to the base reach every variant except its overridden values; a variant can be based \
               on a variant (chains); cycles are refused. Pass base (a prefab file) for an empty variant, or \
               instance (a prefab instance in the scene) to make a variant of its prefab with its overrides, which \
               it then uses (Unity's drag of an instance into the Project window, 'Prefab Variant'). Edit the \
               variant with editor.prefab_open. Returns editor.prefab_variant_info of the new file.",
        params_schema: schema!({
            "base": string!("The prefab to base it on, relative to assets/, e.g. 'prefabs/Lamp.scn.ron'."),
            "instance": entity!("Instead of base: a prefab instance whose prefab and overrides the variant takes."),
            "path": string!("The new file, relative to assets/ (default: next to the base, '<Base> Variant.scn.ron', numbered when taken)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.prefab_variant_info",
        help: "What a prefab file is: {path, is_variant, base, chain: [bases, nearest first], cycle: null or the \
               files that lead back to themselves, overrides: [{object, component, type_path, field, removed}] (the \
               variant's own; field = the overridden property, empty for a whole component), removed_objects, \
               added_objects: how many objects the variant adds under its base's objects}.",
        params_schema: schema!({
            "path": string!("The prefab file relative to assets/, e.g. 'prefabs/Lamp Variant.scn.ron'."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.prefab_apply_override",
        help: "Write an overridden component of a part of a prefab instance, or one property of it (field), into a \
               prefab file (Unity's Apply for one component or property; in Prefab Mode of a variant this is 'Apply \
               to Base Prefab': the variant's override moves into the base file). target=prefab (default) writes \
               it into the file the part comes from: every instance of that prefab gets it and the override goes. \
               For a part of a nested prefab or of a variant's base, target=outer is Unity's 'Apply as Override in \
               Prefab <outer>': it becomes an override of the nested instance inside the outer prefab file (the \
               variant), so only that prefab gets it. editor.prefab_overrides lists apply_targets. The file edit is \
               an undo step. Returns {applied_to: file, target, object, component, field}.",
        params_schema: schema!({
            "entity": entity!("The part (an object inside an instance), or the instance with 'object'."),
            "object": string!("The part's path below the instance given as entity, e.g. 'Lamp/Bulb'."),
            "component": string!("The overridden component: short name or type path, e.g. 'MaterialSpec'."),
            "field": string!("Just this property of it, e.g. 'translation' or 'base_color' (default: all of the component's overrides)."),
            "target": enumeration!("Which file (default prefab).", ["prefab", "outer"]),
        }, required: ["entity", "component"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.duplicate",
        help: "Duplicate entities including their children and components; the copies get the same parent and become \
               the selection. Pass entity or entities. Returns {ids: [new ids]}.",
        params_schema: schema!({
            "entity": entity!("One entity to duplicate."),
            "entities": entities!("Several entities to duplicate."),
        }),
        mutates: true,
    },
    // --- Hierarchy / transform --------------------------------------------------
    MethodSpec {
        name: "editor.rename",
        help: "Rename an entity (sets its Name component).",
        params_schema: schema!({
            "entity": entity!("The entity to rename."),
            "name": string!("New name."),
        }, required: ["entity", "name"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.reparent",
        help: "Move an entity under a new parent (null = scene root), optionally at a sibling index. The world \
               transform is kept, so the entity does not jump.",
        params_schema: schema!({
            "entity": entity!("The entity to move."),
            "parent": r#"{"type":["integer","string","null"],"description":"New parent entity (id, name or path), or null to make it a root entity."}"#,
            "index": integer!("Position among the new parent's children (default: last)."),
        }, required: ["entity"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.set_transform",
        help: "Set an entity's local transform (relative to its parent). Any of position, rotation (Euler degrees, \
               YXZ), scale; look_at turns it to face a point or entity. relative=true adds position/rotation to the \
               current values and multiplies scale. Returns the new {position, rotation, scale}.",
        params_schema: schema!({
            "entity": entity!("The entity to move."),
            "position": vec3!("Local position [x, y, z]."),
            "rotation": vec3!("Euler degrees [pitch, yaw, roll], applied YXZ."),
            "scale": r#"{"type":["array","number"],"items":{"type":"number"},"description":"[x, y, z], or one number for uniform scale."}"#,
            "look_at": vec3_or_entity!("Rotate so the entity's forward (-Z) faces this world point [x, y, z] or entity. Applied after position."),
            "relative": boolean!("Add to position/rotation and multiply scale instead of replacing them. Default false."),
        }, required: ["entity"]),
        mutates: true,
    },
    // --- Components -------------------------------------------------------------
    MethodSpec {
        name: "editor.set_component",
        help: "Set a component's value on an entity (inserted if missing). component is a short name ('PointLight') \
               or full type path; value is Bevy reflect JSON. With merge=true (default) value is deep-merged into the \
               current (or default) value, so you can pass only the fields to change, e.g. {\"intensity\": 2000}. \
               Use editor.entity to see current values and formats.",
        params_schema: schema!({
            "entity": entity!("Target entity."),
            "component": string!("Component short name like 'PointLight' or full type path like 'bevy_light::point_light::PointLight'."),
            "value": any!("Component value in Bevy reflect JSON: Vec3 = [x, y, z], Quat = [x, y, z, w], Color = {'Srgba': {'red': 1, 'green': 0, 'blue': 0, 'alpha': 1}} (with double quotes in real JSON), enums = {'Variant': {...}} or 'Variant'."),
            "merge": boolean!("Deep-merge value into the current value (default true). false replaces the whole component."),
        }, required: ["entity", "component", "value"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.add_component",
        help: "Add a component to an entity. Without value it gets its default; a given value is merged over the \
               default. Fails if the type is not a reflected component (see editor.component_types).",
        params_schema: schema!({
            "entity": entity!("Target entity."),
            "component": string!("Component short name or full type path."),
            "value": any!("Optional initial value (Bevy reflect JSON), merged over the default."),
        }, required: ["entity", "component"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.remove_component",
        help: "Remove a component from an entity.",
        params_schema: schema!({
            "entity": entity!("Target entity."),
            "component": string!("Component short name or full type path."),
        }, required: ["entity", "component"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.set_material",
        help: "Edit the StandardMaterial of a mesh entity. Only the given properties change. If the material is shared \
               with other entities (including a .material.ron file) it is copied first, so only this entity changes. \
               Pass asset to use a shared material file instead: every object using that file changes when the file does.",
        params_schema: schema!({
            "entity": entity!("Mesh entity whose material to edit."),
            "asset": string!("Shared material file relative to assets/, e.g. 'materials/gold.material.ron' (other properties are ignored)."),
            "color": color!("Base color."),
            "metallic": number!("0 (dielectric) .. 1 (metal)."),
            "roughness": number!("Perceptual roughness 0 (mirror) .. 1 (matte)."),
            "emissive": color!("Emitted light color (black = none)."),
            "emissive_strength": number!("Multiplier for emissive (e.g. 1..50 for a visible glow with bloom)."),
            "texture": r#"{"type":["string","null"],"description":"Base color texture path relative to assets/ (e.g. 'textures/brick.png'); empty string or null removes it."}"#,
            "unlit": boolean!("Ignore lighting (flat color)."),
            "transparent": boolean!("Alpha blending on (use with a color alpha below 1)."),
            "double_sided": boolean!("Render back faces too (also disables back-face culling)."),
        }, required: ["entity"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.edit_material_file",
        help: "Change a shared material file (*.material.ron, like Unity's .mat): every object using it updates. Only \
               the given properties change. The file is written at once and the change is one undo step (editor.undo \
               writes the old file back). Returns {path, material, objects_using_it}. To change one object only, use \
               editor.set_material.",
        params_schema: schema!({
            "path": string!("Material file relative to assets/, e.g. 'materials/gold.material.ron'."),
            "color": color!("Base color."),
            "metallic": number!("0 (dielectric) .. 1 (metal)."),
            "roughness": number!("Perceptual roughness 0 (mirror) .. 1 (matte)."),
            "emissive": color!("Emitted light color (black = none)."),
            "emissive_strength": number!("Multiplier for emissive."),
            "texture": r#"{"type":["string","null"],"description":"Base color texture relative to assets/; empty string or null removes it."}"#,
            "unlit": boolean!("Ignore lighting (flat color)."),
            "transparent": boolean!("Alpha blending on."),
            "double_sided": boolean!("Render back faces too."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.component_types",
        help: "Component types that can be added: [{name, type_path, category, default}] where default is the default \
               value in reflect JSON (a template for set_component). By default only scene-friendly components; \
               all=true lists every reflected component.",
        params_schema: schema!({
            "filter": string!("Case-insensitive substring of the name or type path."),
            "all": boolean!("Every reflected component, not only the curated scene components. Default false."),
        }),
        mutates: false,
    },
    // --- Terrain ------------------------------------------------------------------
    MethodSpec {
        name: "editor.terrain_create",
        help: "Create a terrain (GameObject > 3D Object > Terrain): an object with a Terrain component, a Collider3d (its \
               Auto shape is the terrain's heightfield) and a new flat data file assets/<folder>/<name>.terrain with the \
               heights and painted texture weights. The terrain spans size meters from its position along +X and +Z \
               (default position: centered on the world origin). Shape it with editor.terrain_generate and \
               editor.terrain_brush, texture it with editor.terrain_layers. Returns {id, name, data, size, max_height, \
               resolution, position}.",
        params_schema: schema!({
            "name": string!("Object name, also the data file's name (default 'Terrain'; numbered when taken)."),
            "size": r#"{"type":["number","array"],"items":{"type":"number"},"description":"Width (X) and length (Z) in meters: [width, length] or one number for a square (default 200)."}"#,
            "max_height": number!("Meters of the highest possible point (default 60). Heights are stored relative to it."),
            "resolution": integer!("Height samples per side: 33, 65, 129, 257 (default), 513 or 1025."),
            "position": vec3!("Where the terrain's corner goes [x, y, z] (default: centered on the origin)."),
            "folder": string!("Folder for the data file inside assets/ (default 'terrains')."),
            "parent": entity!("Parent entity (default: scene root)."),
            "select": boolean!("Select the new terrain (default true)."),
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.terrain_brush",
        help: "One brush stroke on a terrain (one undo step; the data file is saved): a dab of the tool at each point, \
               in order. raise / lower: strength = meters added or removed at the brush center per point (default 1). \
               set_height: moves the ground towards height (world Y) by strength 0..1 per point (default 1 = all the \
               way). smooth: strength 0..1 per point (default 0.5). paint: moves the weights towards layer (an index \
               into the terrain's layers) by strength 0..1 (default 1). The brush fades from its center (hardness 0 = \
               soft, 1 = hard edge). For a line, pass points about radius / 2 apart. Returns {entity, dabs, changed \
               (grid rectangle or null), height_range: [lowest, highest] world Y}.",
        params_schema: schema!({
            "entity": entity!("The terrain."),
            "tool": enumeration!("The brush.", ["raise", "lower", "set_height", "smooth", "paint"]),
            "points": r#"{"type":"array","items":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2},"description":"Brush centers as world [x, z] pairs, applied in order."}"#,
            "radius": number!("Brush radius in meters (default 5)."),
            "strength": number!("raise / lower: meters per point at the center; set_height, smooth, paint: 0..1 per point."),
            "height": number!("set_height: the target height (world Y)."),
            "layer": integer!("paint: the layer index (0..3, an existing layer)."),
            "hardness": number!("0 = soft falloff from the center, 1 = hard edge (default 0.5)."),
        }, required: ["entity", "tool", "points"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.terrain_generate",
        help: "Shape a whole terrain in one call (one undo step; the data file is saved). kind=noise: rolling hills from \
               fractal noise up to height meters (default half the max height), the largest hills about scale meters \
               across (default a quarter of the terrain), octaves layers of detail (default 5; more = rougher), seed \
               picks the landscape. kind=flat: every point at height meters above the terrain's origin. Refine \
               afterwards with editor.terrain_brush. Returns {entity, kind, height_range}.",
        params_schema: schema!({
            "entity": entity!("The terrain."),
            "kind": enumeration!("What to make (default noise).", ["noise", "flat"]),
            "seed": integer!("noise: which landscape (default 0)."),
            "scale": number!("noise: size of the largest hills in meters."),
            "octaves": integer!("noise: layers of detail, 1..12 (default 5)."),
            "height": number!("noise: the highest hills in meters; flat: the height in meters (default 0)."),
        }, required: ["entity"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.terrain_height",
        help: "The terrain surface under a world point: {entity, height (world Y), normal}. Without entity: the highest \
               terrain at (x, z). Put objects on the ground with it (position y = height). Fails when no terrain is \
               under the point.",
        params_schema: schema!({
            "x": number!("World X."),
            "z": number!("World Z."),
            "entity": entity!("Only this terrain (default: any)."),
        }, required: ["x", "z"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.terrain_layers",
        help: "A terrain's texture layers (Unity's Terrain Layers: up to 4, blended by the painted weights; layer 0 \
               covers a new terrain). Without set it returns them; set replaces the list, each layer a texture path or \
               {texture, normal_map, tile_size (meters per repeat: a number or [x, z], default 8), tile_offset, \
               metallic, smoothness}. Paint them with editor.terrain_brush tool=paint. Returns {entity, layers}.",
        params_schema: schema!({
            "entity": entity!("The terrain."),
            "set": r#"{"type":"array","items":{"type":["string","object"]},"description":"The new layer list (at most 4): texture paths or layer objects."}"#,
        }, required: ["entity"]),
        mutates: true,
    },
    // --- Modeling (ProBuilder) ---------------------------------------------------
    MethodSpec {
        name: "editor.promesh_create",
        help: "Create a ProBuilder shape object (GameObject > ProBuilder > New Shape): an editable polygon mesh \
               (ProMesh) plus the ProShape it came from, whose parameters stay editable (Inspector, or \
               editor.set_component on ProShape) until the mesh is edited. Shapes: cube, plane, cylinder, cone, \
               sphere (an icosphere), torus, stairs, curved_stairs, arch, pipe, prism, door. params overrides the \
               defaults by name (cube: size; plane: size [w, d], subdivisions [x, z]; cylinder: radius, height, \
               sides, height_segments, smooth; cone: radius, height, sides, smooth; sphere: radius, subdivisions \
               0-5, smooth; torus: major_radius, minor_radius, rows, columns, smooth; stairs: size [w, h, d], steps; \
               curved_stairs: inner_radius, width, height, angle_degrees, steps; arch: radius, thickness, depth, \
               angle_degrees, segments; pipe: radius, thickness, height, sides, smooth; prism: size; door: size \
               [w, h, thickness], opening [w, h]); one number for a vector sets all its components. Shapes are \
               centered on their bounds; without position the object sits on the ground in front of the Scene \
               camera. Returns {id, name, vertices, faces, closed, shape, params, position}.",
        params_schema: schema!({
            "shape": enumeration!("The shape.", [
                "cube", "plane", "cylinder", "cone", "sphere", "torus", "stairs", "curved_stairs", "arch", "pipe",
                "prism", "door"
            ]),
            "params": any!("Shape parameters by name, e.g. {'size': [2, 1, 1]} or {'radius': 1, 'sides': 24}; missing ones keep their defaults."),
            "name": string!("Object name (default: the shape's name)."),
            "position": vec3!("Local position [x, y, z] (default: on the ground in front of the Scene camera)."),
            "rotation": vec3!("Euler degrees [pitch, yaw, roll], applied YXZ."),
            "parent": entity!("Parent object (default: scene root)."),
            "select": boolean!("Select the new object (default true)."),
        }, required: ["shape"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.promesh_info",
        help: "A ProBuilder mesh (ProMesh) in numbers: vertex, face, edge and triangle counts, closed (watertight), \
               volume (when closed), local bounds, material slots, the shape it was made from (null once edited), \
               editing (the Scene view's Edit Mesh tool is on it), and face_list: each face's index, vertices \
               (position indices, counter-clockwise seen from outside), center, normal, material slot and smoothing \
               group, in local space. positions=true adds the vertex positions. Face and position indices are what \
               editor.promesh_edit takes.",
        params_schema: schema!({
            "entity": entity!("The ProBuilder mesh object."),
            "face_list": boolean!("List the faces (default true)."),
            "positions": boolean!("Also list the vertex positions (default false)."),
            "limit": integer!("At most this many faces in face_list (default 500)."),
        }, required: ["entity"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.promesh_edit",
        help: "Edit a ProBuilder mesh like ProBuilder's element tools (one undo step). op: extrude (faces move out \
               by amount along their normals, default 0.5, with walls to where they were; method vertex_normal \
               (default: neighbouring faces move together), face_normal (the group moves along its average normal) \
               or individual (each face on its own); given only edges, open border edges grow new faces), inset \
               (each face gets a smaller copy amount inside it, default 0.1), delete (faces), flip (the faces' \
               normals), subdivide (faces into quads around their centers), detach (faces to a new object), \
               set_material (faces get material slot `slot`), set_smoothing (faces get smoothing group `group`; 0 = \
               hard edges), connect (edges: new edges join the midpoints of two or more selected edges of a face), \
               collapse (vertices merge into one at their center), weld (vertices closer than amount, default 0.01, \
               merge; no vertices = all), move (faces / edges / vertices move by offset, local space), bevel (edges \
               shared by two faces, or the outline of the faces, become a chamfer amount wide, default 0.1), bridge \
               (faces between two open edges or two open edge loops with the same number of edges), \
               insert_edge_loop (a loop cut across the ring of quads through each edge, amount = where along the \
               edges, default 0.5), fill_hole (a face closes each open border the elements touch; none given: all), \
               merge_faces (neighbouring faces become one polygon), triangulate (faces), mirror (copies of the faces, \
               all when none are given, mirrored across the object's plane normal to axis x / y / z, weld true \
               shares the seam so a half model closes), center_pivot / set_pivot (the object's origin moves to the \
               mesh's center / the elements' center; the mesh stays in place), set_color (vertex colour `color` \
               [r, g, b] 0..1 or \"#rrggbb\" on the faces, or on the vertices / edges' vertices), clear_color, and \
               selection commands that leave the mesh as it is: select_loop, select_ring (edges; faces: the quad \
               strip through / across them), grow, shrink, select_hole (the open borders' edges), select_material, \
               select_smoothing (faces like the given ones). Faces are indices from editor.promesh_info, edges are \
               [a, b] position index pairs, vertices are position indices. Editing bakes the shape (removes \
               ProShape). Returns {id, name, vertices, faces, closed, op, selected (the elements selected \
               afterwards, e.g. the extruded faces or the bevel's strips), new_object (detach)}.",
        params_schema: schema!({
            "entity": entity!("The ProBuilder mesh object."),
            "op": enumeration!("The operation.", [
                "extrude", "inset", "delete", "flip", "subdivide", "detach", "set_material", "set_smoothing",
                "connect", "collapse", "weld", "move", "bevel", "bridge", "insert_edge_loop", "fill_hole",
                "merge_faces", "triangulate", "mirror", "center_pivot", "set_pivot", "set_color", "clear_color",
                "select_loop", "select_ring", "grow", "shrink", "select_hole", "select_material", "select_smoothing"
            ]),
            "faces": r#"{"type":"array","items":{"type":"integer","minimum":0},"description":"Face indices (editor.promesh_info face_list)."}"#,
            "edges": r#"{"type":"array","items":{"type":"array","items":{"type":"integer","minimum":0},"minItems":2,"maxItems":2},"description":"Edges as [a, b] position index pairs."}"#,
            "vertices": r#"{"type":"array","items":{"type":"integer","minimum":0},"description":"Position indices."}"#,
            "amount": number!("extrude distance (default 0.5), inset amount (default 0.1), weld distance (default 0.01), bevel width (default 0.1) or insert_edge_loop position 0..1 (default 0.5)."),
            "method": enumeration!("extrude: how the faces move.", ["vertex_normal", "face_normal", "individual"]),
            "slot": integer!("set_material: the material slot (0 = the object's own material)."),
            "group": integer!("set_smoothing: the smoothing group (0 = flat, hard edges)."),
            "offset": vec3!("move: local offset [x, y, z]."),
            "axis": enumeration!("mirror: the object axis the mirror plane is normal to (default x).", ["x", "y", "z"]),
            "weld": boolean!("mirror: share the vertices on the mirror plane and drop faces lying in it (default true)."),
            "color": any!("set_color: [r, g, b] or [r, g, b, a] (sRGB 0..1) or a hex string like '#ff8800'."),
        }, required: ["entity", "op"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.promesh_set",
        help: "Write a ProBuilder mesh's raw data, to model directly: positions [[x, y, z], ...] in the object's \
               local space and faces as lists of position indices, counter-clockwise seen from outside (any number \
               of corners, concave allowed, no holes), or {indices, material, smoothing_group, uvs}. materials lists \
               material files by slot (slot 0 empty = the object's own material). Without entity a new object is \
               made (name, position). Replaces a primitive or a ProShape on the object. Returns {id, name, \
               vertices, faces, closed}.",
        params_schema: schema!({
            "entity": entity!("The object to give the mesh (default: a new object)."),
            "positions": r#"{"type":"array","items":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3},"description":"Vertex positions [[x, y, z], ...] in local space."}"#,
            "faces": r#"{"type":"array","items":{"type":["array","object"]},"description":"Faces: [i, j, k, ...] position indices counter-clockwise from outside, or {indices, material, smoothing_group, uvs}."}"#,
            "materials": r#"{"type":"array","items":{"type":"string"},"description":"Material files by slot, relative to assets/ (slot 0 empty = the object's own material)."}"#,
            "name": string!("Name of a new object (without entity)."),
            "position": vec3!("Position of a new object (without entity)."),
        }, required: ["positions", "faces"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.probuilderize",
        help: "Unity's ProBuilderize: turn an object's mesh (a primitive such as cube or sphere, a mesh file, or \
               all meshes of a model) into an editable ProBuilder mesh. Positions are welded, coplanar triangles \
               become polygons, smooth normals become smoothing groups and UVs are kept; the object keeps its \
               material. Returns {id, name, vertices, faces, closed}.",
        params_schema: schema!({ "entity": entity!("The object to convert.") }, required: ["entity"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.promesh_export",
        help: "Export a ProBuilder mesh to a .glb file in the assets folder (the Inspector's Export to GLB): one \
               primitive per material, with the object's material and the slot materials' colors (textures are \
               not embedded). Returns {path, bytes}.",
        params_schema: schema!({
            "entity": entity!("The ProBuilder mesh object."),
            "path": string!("File relative to assets/, e.g. 'models/house.glb' (default models/<name>.glb, numbered when taken; a given path is overwritten)."),
        }, required: ["entity"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.promesh_selection",
        help: "The Scene view's ProBuilder element tool (Edit Mesh): entity turns it on for that object (and \
               selects it), edit=false turns it off; mode picks vertex, edge or face; faces / edges / vertices set \
               the element selection (the tool's move / rotate / scale gizmo sits at its center). Returns {editing, \
               mode, selected, pivot_screen, amounts}: pivot_screen is the selection's center in screenshot pixels \
               as of the last frame the tool drew (drag the gizmo there with editor.ui_drag; Shift held extrudes), \
               null when nothing is selected.",
        params_schema: schema!({
            "entity": entity!("Turn the tool on for this ProBuilder mesh."),
            "edit": boolean!("false turns the tool off."),
            "mode": enumeration!("Element mode.", ["vertex", "edge", "face"]),
            "faces": r#"{"type":"array","items":{"type":"integer","minimum":0},"description":"Select these faces."}"#,
            "edges": r#"{"type":"array","items":{"type":"array","items":{"type":"integer","minimum":0},"minItems":2,"maxItems":2},"description":"Select these edges ([a, b] position index pairs)."}"#,
            "vertices": r#"{"type":"array","items":{"type":"integer","minimum":0},"description":"Select these vertices."}"#,
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.promesh_polyshape",
        help: "ProBuilder's Poly Shape: an outline pulled up into a prism (floors, walls, platforms). points as \
               [[x, y, z], ...] world positions on a plane (the object goes to their center, its Y along the plane's \
               normal, upwards for a level outline), or [[x, z], ...] in the object's own X / Z plane at position \
               (rotation optional); either winding, concave allowed. height (default 1) pulls it along the object's \
               Y (negative: down; 0: one flat face). The object keeps its ProShape (PolyShape {points, height}) until \
               its mesh is edited; entity with points and / or height changes an existing Poly Shape. draw=true turns \
               on the Scene view's Poly Shape tool (clicks add points, Enter closes the outline, then the mouse or \
               Enter sets the height), draw=false turns it off; without points or entity it returns the tool's state \
               {tool: off / drawing / height / editing, points}. Returns {id, name, vertices, faces, closed, points \
               (local [x, z]), height, position}.",
        params_schema: schema!({
            "points": r#"{"type":"array","items":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":3},"description":"The outline: [x, y, z] world points or [x, z] local points."}"#,
            "height": number!("How far the outline is pulled along the object's Y (default 1; negative goes down)."),
            "entity": entity!("An existing Poly Shape to change (its transform stays)."),
            "name": string!("Name of a new object (default 'Poly Shape')."),
            "position": vec3!("With local [x, z] points: the object's position."),
            "rotation": vec3!("With local [x, z] points: Euler degrees [pitch, yaw, roll], applied YXZ."),
            "select": boolean!("Select the new object (default true)."),
            "draw": boolean!("true: turn on the Scene view's Poly Shape tool; false: turn it off."),
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.promesh_uv",
        help: "Read or change the UVs of a ProBuilder mesh's faces (ProBuilder's UV Editor; one undo step). faces \
               (default: all). op: info (default; nothing changes), auto (automatic UVs: projected onto each face's \
               plane, with the settings given laid over the first face's: world_space (project world positions, so \
               textures line up across objects), fill tile / fit / stretch, scale (a number or [u, v]: the texture \
               repeats that much more), offset [u, v], rotation (degrees), flip_u, flip_v; manual UVs are dropped), \
               reset (automatic, default settings), manual (bake the automatic UVs into manual ones), move (manual UVs \
               by offset [u, v]), scale (manual UVs around their center by scale, a number or [u, v]), rotate (manual \
               UVs around their center by degrees, counter-clockwise). move / scale / rotate bake automatic UVs first. \
               Returns {id, name, op, faces: [{index, mode (auto / manual), auto (settings), uvs}], bounds {min, max}}.",
        params_schema: schema!({
            "entity": entity!("The ProBuilder mesh object."),
            "op": enumeration!("What to do.", ["info", "auto", "reset", "manual", "move", "scale", "rotate"]),
            "faces": r#"{"type":"array","items":{"type":"integer","minimum":0},"description":"Face indices (default: all)."}"#,
            "world_space": boolean!("auto: project world positions."),
            "fill": enumeration!("auto: how the UVs fill the face.", ["tile", "fit", "stretch"]),
            "scale": any!("auto / scale: a number or [u, v]."),
            "offset": any!("auto / move: [u, v]."),
            "rotation": number!("auto: degrees."),
            "flip_u": boolean!("auto: mirror u."),
            "flip_v": boolean!("auto: mirror v."),
            "degrees": number!("rotate: degrees, counter-clockwise."),
        }, required: ["entity"]),
        mutates: true,
    },
    // --- Selection / camera / screenshots ---------------------------------------
    MethodSpec {
        name: "editor.select",
        help: "Set the editor selection (what the inspector and gizmo show). An empty array clears it.",
        params_schema: schema!({ "entities": entities!("New selection; [] clears it.") }, required: ["entities"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.focus",
        help: "Frame an entity (default: the current selection) in the editor camera, like pressing F in the viewport.",
        params_schema: schema!({ "entity": entity!("Entity to frame (default: the selection).") }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.align_with_view",
        help: "Unity's GameObject > Align With View (Ctrl+Shift+F): put objects at the Scene view camera's position \
               and rotation (their scale stays; a child keeps its parent). mode 'move' is Move To View (Ctrl+Alt+F): \
               only to the point the Scene view looks at, rotation kept. In the 2D Scene view objects keep their z. \
               Returns {placed, objects: [{entity, name, position, rotation}]} (world space, rotation in degrees).",
        params_schema: schema!({
            "mode": enumeration!("align (default): the camera's position and rotation; move: the point the view looks at.", ["align", "move"]),
            "entities": entities!("Objects to place (default: the selection)."),
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.camera",
        help: "Move the editor (scene view) camera and return its pose {position, pivot, distance, yaw, pitch, two_d, \
               center_2d, height_2d}. In 3D it orbits a pivot: set position+look_at, or pivot/distance/yaw/pitch. \
               two_d switches the Scene view to 2D (orthographic, looking down -Z, for sprites), where center and \
               height (world units shown top to bottom) place it and look_at centres it; the 3D-only parameters \
               (position, pivot, distance, yaw, pitch, view, ortho) switch back to 3D. view looks at the pivot from \
               one side like the orientation gizmo's arms (top, right, front... ; free = perspective from above \
               and aside); ortho is Unity's Iso (orthographic 3D). Call with no params to read it.",
        params_schema: schema!({
            "position": vec3!("Camera position [x, y, z]."),
            "look_at": vec3_or_entity!("Point [x, y, z] or entity to look at (becomes the orbit pivot; in 2D the centre)."),
            "pivot": vec3!("Orbit pivot [x, y, z]."),
            "distance": number!("Distance from the pivot."),
            "yaw": number!("Yaw in degrees around +Y (0 = looking toward -Z)."),
            "pitch": number!("Pitch in degrees (negative = looking down)."),
            "two_d": boolean!("The 2D Scene view on or off (the toolbar's 2D button)."),
            "view": enumeration!("Look at the pivot from this side (the orientation gizmo).", ["top", "bottom", "left", "right", "front", "back", "free"]),
            "ortho": boolean!("Iso (orthographic) 3D view on or off (click the orientation gizmo's centre)."),
            "center": vec2!("2D view centre [x, y]."),
            "height": number!("2D view height in world units."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.screenshot",
        help: "Save a PNG screenshot of the 3D viewport (or the whole editor window). Returns {path, pending: true}; the \
               file is written 1-3 frames later. Through MCP the image is waited for and returned inline.",
        params_schema: schema!({
            "path": string!("Output .png path, absolute or relative to the project dir (default <project>/screenshots/shot-<n>.png)."),
            "region": enumeration!("viewport = only the 3D view (default); window = the whole editor UI.", ["viewport", "window"]),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.record",
        help: "Record the editor window to a video (Unity's Recorder; Window > General > Recorder). action start: the \
               window is captured at fps (default 30, read back from the GPU, so it works unfocused or covered; the \
               window renders at full speed meanwhile) and streamed to ffmpeg, which writes an H.264 .mp4 (ffmpeg must \
               be on PATH, or pass its path). The video keeps real time: a frame the editor missed repeats the one \
               before (repeated). stop: ends it; the writer then finishes the file (state finishing, then idle with \
               exists: true). status (default): the state. Returns {state idle|recording|finishing, path, elapsed, \
               frames, repeated, dropped, seconds, size [w, h], error, exists}. While it records, synthetic input \
               (editor.ui_*) has a drawn cursor (an arrow, a ring on each press), so a recorded demo shows where it \
               clicks; screenshots stay without it.",
        params_schema: schema!({
            "action": enumeration!("start, stop or status (default).", ["start", "stop", "status"]),
            "path": string!("Output .mp4 (start), absolute or relative to the project dir (default <project>/recordings/rec-<time>.mp4)."),
            "fps": integer!("Frames per second, 1-60 (default 30)."),
            "crf": integer!("H.264 quality 0-51, lower is better (default 18)."),
            "ffmpeg": string!("The ffmpeg program (default 'ffmpeg' on PATH)."),
            "window_size": any!("[width, height]: first resize the editor window to these physical pixels (e.g. [1920, 1080] for a 1080p video; set it, wait a moment, then start)."),
            "ui_scale": any!("Pixels per UI point: 2 with window_size [3840, 2160] draws the 1080p layout with twice the detail (zoom-ins stay sharp); the text system goes back to the display's own scale."),
        }),
        mutates: false,
    },
    // --- Synthetic UI input -------------------------------------------------------
    MethodSpec {
        name: "editor.ui_find",
        help: "List the widgets visible in the editor UI: buttons, labels, text fields, checkboxes, numbers, combo boxes \
               ... with their text and where they are (rect [x, y, w, h] and center [x, y] in pixels of an \
               editor.screenshot region=window image), plus value, placeholder, checked and enabled=false where they \
               apply. Filter by text (case-insensitive; exact matches first, then prefix, then substring) and role. \
               Use it to find what to click instead of reading pixels off a screenshot; editor.ui_click / ui_drag \
               also take a widget's text directly. The game's own Bevy UI in the Game view is listed too: role \
               game_button (a Button, named by the text under it) and game_text, so a game's menus can be played \
               by their text. The tree is only built while the API is in use: right after a \
               quiet period the first call may ask to be repeated.",
        params_schema: schema!({
            "text": string!("Only widgets whose text, value or placeholder contains this."),
            "role": enumeration!("Only widgets of this kind.", ["button", "label", "link", "text_input", "checkbox", "radio", "combo_box", "slider", "number", "color", "image", "window", "scroll_bar", "splitter", "other"]),
            "limit": integer!("At most this many (default 150)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.ui_click",
        help: "Click in the editor UI like a user: synthetic input (the real mouse never moves; works with the window in \
               the background). x/y are pixels of an editor.screenshot region=window image. Returns {queued_frames, \
               pending_frames}: the events play over the next frames (one press or release per frame); wait until \
               editor.info ui_input_pending is 0 before the next screenshot. Prefer the dedicated editor.* methods; use \
               this to test the UI itself. While playing, a click on the Game view reaches the game too: its bevy_ui \
               buttons (Interaction), Bevy picking and mouse input, as a real click would.",
        params_schema: schema!({
            "target": string!("Click this widget instead of x/y: its text, as editor.ui_find matches it (e.g. 'Play', 'Ball', 'Add Component'). Several equally good matches are an error listing them; add role or index."),
            "role": string!("With target: only widgets of this role (button, text_input, checkbox ...)."),
            "index": integer!("With target: which of several equal matches (0 = first in reading order)."),
            "x": number!("Pixels from the left of the window screenshot (without target)."),
            "y": number!("Pixels from the top of the window screenshot (without target)."),
            "button": enumeration!("Mouse button (default left).", ["left", "right", "middle"]),
            "double": boolean!("Double click. Default false."),
            "hold": integer!("Frames the button stays down between press and release (default 2, like a real click; 0 releases on the next frame)."),
            "modifiers": r#"{"type":"array","items":{"type":"string","enum":["ctrl","shift","alt"]},"description":"Keys held during the click, e.g. ['shift'] to add to the selection; in the Scene view ['ctrl'] picks what has no mesh (colliders, triggers, particle emitters)."}"#,
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.ui_hover",
        help: "Rest the pointer over a point or widget of the editor UI for some frames, without pressing a button \
               (synthetic input, like editor.ui_click), with modifier keys held meanwhile: tooltips, hover cards, and \
               Ctrl+hover in the Code tab (underline + definition card). Take the screenshot while it is still pending \
               (editor.info ui_input_pending > 0) to see what shows while the keys are held.",
        params_schema: schema!({
            "target": string!("Hover this widget instead of x/y: its text, as editor.ui_find matches it."),
            "role": string!("With target: only widgets of this role."),
            "index": integer!("With target: which of several equal matches (0 = first)."),
            "x": number!("Pixels from the left of the window screenshot (without target)."),
            "y": number!("Pixels from the top of the window screenshot (without target)."),
            "frames": integer!("How many frames to stay (1-600, default 20)."),
            "modifiers": r#"{"type":"array","items":{"type":"string","enum":["ctrl","shift","alt"]},"description":"Keys held while hovering, e.g. ['ctrl']."}"#,
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.ui_drag",
        help: "Drag in the editor UI (synthetic input, like editor.ui_click): press at `from`, move to `to` over `steps` \
               frames, release. Use it for sliders, dock tabs, drag-and-drop (an asset onto a field or the Scene view, \
               a Hierarchy row onto another) and the Scene view's rectangle selection.",
        params_schema: schema!({
            "from": r#"{"type":["array","string"],"items":{"type":"number"},"minItems":2,"maxItems":2,"description":"Start [x, y] in pixels of the window screenshot, or a widget's text (its center), e.g. 'gold.material.ron'."}"#,
            "to": r#"{"type":["array","string"],"items":{"type":"number"},"minItems":2,"maxItems":2,"description":"End [x, y] in pixels, or a widget's text, e.g. 'Ball' (a Hierarchy row)."}"#,
            "button": enumeration!("Mouse button (default left).", ["left", "right", "middle"]),
            "steps": integer!("Frames of movement between press and release (2-120, default 8)."),
            "modifiers": r#"{"type":"array","items":{"type":"string","enum":["ctrl","shift","alt"]},"description":"Keys held during the drag."}"#,
        }, required: ["from", "to"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.ui_scroll",
        help: "Scroll the mouse wheel over a point of the editor UI (synthetic input): lists, the Code tab, the Scene \
               view (zoom).",
        params_schema: schema!({
            "x": number!("Pixels from the left of the window screenshot."),
            "y": number!("Pixels from the top of the window screenshot."),
            "lines": number!("Wheel lines; positive scrolls up, negative down (default -3)."),
            "horizontal": number!("Horizontal wheel lines (default 0)."),
        }, required: ["x", "y"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.ui_type",
        help: "Type text into the focused editor field (synthetic key presses; click the field with editor.ui_click \
               first). '\\n' presses Enter, '\\t' Tab. Up to 2000 characters.",
        params_schema: schema!({ "text": string!("The text to type.") }, required: ["text"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.ui_key",
        help: "Press one key in the editor (synthetic input), optionally with modifiers: shortcuts like ctrl+Z, Delete, \
               F (frame selection), W/E/R (tools), F2 (rename what is selected in the Hierarchy or the Assets panel, \
               whichever was clicked last), Escape, Enter, arrow keys, F1-F12. While a text field has keyboard \
               focus (editor.info ui_text_focus) keys go to it, Ctrl+Z included; press Escape first to leave it. \
               While playing, the game sees the key too when it has the Game view focus (editor.info game_focus: \
               Play gives it, Escape or a click outside the game takes it back, a click on the game returns it); \
               hold_frames keeps it down that many frames, e.g. W with hold_frames 60 walks for about a second (with modifiers \
               ['shift'] it sprints).",
        params_schema: schema!({
            "key": string!("Key name: Enter, Escape, Tab, Backspace, Delete, Space, Up/Down/Left/Right, Home, End, PageUp, PageDown, F1-F12, or one letter or digit."),
            "modifiers": r#"{"type":"array","items":{"type":"string","enum":["ctrl","shift","alt"]},"description":"Keys held, e.g. ['ctrl'] for ctrl+key."}"#,
            "hold_frames": integer!("Frames to keep the key down before releasing it (default 0: a tap; max 3600)."),
        }, required: ["key"]),
        mutates: false,
    },
    // --- Scenes / assets --------------------------------------------------------
    MethodSpec {
        name: "editor.new_scene",
        help: "Close the current scene and start an empty one. Unsaved changes are lost: check editor.info \
               unsaved_changes and editor.save_scene first.",
        params_schema: schema!(),
        mutates: true,
    },
    MethodSpec {
        name: "editor.projects",
        help: "The projects this editor knows without being told a folder: the engine's sample project and the games \
               in its games/ folder. Returns {projects: [{name, path, open}], games_dir}.",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.open_project",
        help: "Open another project without going through the Project Hub: this editor closes and the stock \
               editor starts on that project, on the same port; wait until editor.info answers and names it (a \
               project with Rust code is handed on to its own editor, which is built first when it has to be). \
               Unsaved changes in the current scene are lost. Not while playing. An error in a project's own \
               editor that was started by hand (it has no stock editor to start).",
        params_schema: schema!({
            "path": string!("The project's folder (it holds project.ron), absolute or relative to where the editor was started, e.g. 'games/arena_test'."),
        }, required: ["path"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.new_game",
        help: "Make a new game project with Rust code in the engine's games/ folder (bevy-editor --new-game; \
               for people working in the engine's own workspace, docs/GAME_CODE.md): project.ron, a crate with a \
               sample component, system and plugin, a player binary, README and AGENTS.md. By default the editor \
               then restarts on it (as editor.open_project), builds its code and loads it. Returns {path, \
               restarting}. A project of its own anywhere else comes from a template: bevy-editor --new-project \
               <dir> --template third_person (docs/RUST_SCRIPTING.md).",
        params_schema: schema!({
            "name": string!("The game's name: letters, digits, spaces, '-' and '_' ('Space Miner' becomes games/space_miner)."),
            "open": boolean!("Open the new project in this editor (default true). false: only create it."),
        }, required: ["name"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.open_scene",
        help: "Open a scene file (.scn.ron). Unsaved changes in the current scene are lost.",
        params_schema: schema!({
            "path": string!("Scene path relative to the project's assets/ folder (e.g. 'scenes/main.scn.ron') or absolute; .scn.ron is added if missing."),
        }, required: ["path"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.save_scene",
        help: "Save the scene. Without path it saves to the current file; with path it saves as a new file (relative to \
               assets/, .scn.ron added) and makes that the current file. Not allowed during Play mode. Returns {path}.",
        params_schema: schema!({
            "path": string!("Save-as path relative to assets/ (e.g. 'scenes/level1') or absolute."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.list_scenes",
        help: "List the .scn.ron scene files in the project's assets/ folder (paths relative to assets/).",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.project_settings",
        help: "The project's settings (project.ron, Edit > Project Settings): name, startup_scene (opened by the \
               built game and by the editor on start), window_width / window_height (the game's window: the Game \
               view shows the game at this size), transparent_window and vsync (built game only), source_dirs \
               (more code folders indexed with the project), fast_code_builds (the game's Rust code unoptimized in \
               the editor: quicker reloads), and Unity's Project Settings sections: physics \
               {gravity: [x, y, z] m/s², layers: collision layer names, ignored_pairs: [[a, b]] layer pairs that \
               don't collide, queries_hit_triggers: queries hit triggers unless they say otherwise}, time {fixed_timestep: seconds per physics / FixedUpdate step, \
               time_scale: game speed while playing, target_frame_rate: regular frames a second while playing (0 = \
               no limit), maximum_delta: the longest a frame counts as, seconds}, audio {volume: 0..1}, quality {shadow_resolution, \
               shadow_distance, shadow_cascades, soft_shadows} (Unity's Quality page), input {actions: [{name, kind: \
               Button|Axis|Vector2, bindings: [{\"Key\": \"Space\"}, {\"MouseButton\": \"Left\"}, \
               {\"GamepadButton\": \"South\"}, {\"GamepadAxis\": \"LeftStickX\"}, {\"Axis1d\": {negative, \
               positive}}, {\"Composite2d\": {up, down, left, right}}, {\"GamepadStick\": \"Left\"}, \
               \"MouseDelta\", \"MouseScroll\", {\"MouseWheel\": \"Down\"} (one way of the wheel as a button: Up, Down, \
               Left, Right)], interactions (optional; Unity's Interactions on the action, in order): [{\"Press\": \
               {press_point, behavior: PressOnly|ReleaseOnly|PressAndRelease}}, {\"Hold\": {duration, press_point}}, \
               {\"Tap\": {duration, press_point}}, {\"SlowTap\": {duration, press_point}}, {\"MultiTap\": {tap_count, \
               tap_time, tap_delay, press_point, hold_last_tap}}] (seconds; a missing parameter takes Unity's default), \
               binding_interactions (optional; on one binding instead of the action's): [{binding: index, interactions: \
               [...]}]}], dead_zone} (Unity's input actions: scripts read them with action_pressed / action_vector / \
               action_performed, game code with Res<InputActions>; keys are Bevy KeyCode names), build \
               {strip_unused_assets: builds ship only what the Scenes In Build use (default true), always_include: \
               folders under assets/ that always ship whole (default [resources])}. \
               Also returns the file path and the scenes to pick from.",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.set_project_settings",
        help: "Change project settings (only the ones passed) and save project.ron; the editor uses them at once \
               (the Game view's size, the window title, the code index, gravity, the fixed timestep, the time \
               scale while playing, the volume). A section changes only what it names, e.g. {\"time\": \
               {\"time_scale\": 0.5}}. Checked first: the startup scene must exist in assets/, the size be \
               16..16384, source folders exist, gravity within ±1000, fixed_timestep 0.001..0.5, time_scale \
               0..100, target_frame_rate 0..1000, maximum_delta 0.01..10, volume 0..1. Returns {changed, settings, notes}.",
        params_schema: schema!({
            "name": string!("Project name (window titles)."),
            "startup_scene": string!("Scene relative to assets/, e.g. 'scenes/main.scn.ron'."),
            "window_width": integer!("The game's window width in pixels."),
            "window_height": integer!("The game's window height in pixels."),
            "transparent_window": boolean!("The built game's window is see-through where it clears to a transparent color."),
            "source_dirs": any!("Array of code folders (absolute or relative to the project folder)."),
            "fast_code_builds": boolean!("Compile the game's own Rust code unoptimized in the editor: edits reload in about half the time, the code runs slower while playing in the editor. Not the built game. Changing it builds the game's code once in full."),
            "vsync": boolean!("The built game waits for the display between frames."),
            "physics": any!("{gravity: [x, y, z] in m/s² (default [0, -9.81, 0]), layers: [names] (collision layers, max 32, the first is the default), ignored_pairs: [[a, b]] (layer pairs that don't collide: Unity's Layer Collision Matrix), queries_hit_triggers: bool (Unity's Queries Hit Triggers, default true)}."),
            "time": any!("{fixed_timestep: seconds (default 1/64), time_scale: speed while playing (default 1)}."),
            "audio": any!("{volume: 0..1 (default 1)}."),
            "build_scenes": any!("Array of scene paths after the startup scene: File > Build Settings' Scenes In Build (build index 1, 2, …; the startup scene is 0). Scripts load them with load_scene(index)."),
            "quality": any!("{shadow_resolution: Low | Medium | High | VeryHigh (512..4096, default High), shadow_distance: metres (default 150), shadow_cascades: 1..4 (default 4), soft_shadows: bool (default true)} (Unity's Quality page; anti-aliasing is per camera: CameraEffects)."),
            "input": any!("{actions: [{name, kind, bindings, interactions, binding_interactions}], dead_zone}: the whole input action list (see editor.project_settings); interactions are checked (times and press points above 0, binding indexes that exist)."),
            "tags": any!("Array of tag names, starting with 'Untagged' (Unity's Tags; objects pick one with the Tag component, scripts use find_with_tag)."),
            "build": any!("{strip_unused_assets: bool (default true: builds ship only what the Scenes In Build use, see editor.build_dependencies), always_include: [folders under assets/ that always ship whole, Unity's Resources] (default [resources])}."),
            "navigation": any!("{areas: [{name, cost}]}: the NavMesh areas (Unity's Navigation Areas), the whole list: 0 Walkable, 1 Not Walkable, 2 Jump (built in, names fixed), then your own, max 32; cost per meter at least 1. NavMeshModifier, NavMeshModifierVolume, NavMeshLink and agents' avoid_areas name them.")
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.input_actions",
        help: "The project's input actions (Project Settings > Input; Unity's Input System) with their bindings and \
               what each reads now: {actions: [{name, kind, bindings, interactions, binding_interactions, pressed, value: \
               [x, y], phase: Waiting|Started|Performed, performed_by (the interaction that performed this frame, or \
               null), history: {started, performed, canceled, last_performed_by} (counts so far: check a Tap, Hold or \
               Multi Tap without catching its frame), directions: [the directions of a Vector2 or Axis held now: Up, \
               Down, Left, Right]}], dead_zone, overrides \
               (the player's rebound controls while playing: [{path: {action, index, part}, binding}]), rebinding \
               (the binding a script's start_rebind waits a press for, or null), devices (what the keyboard, mouse \
               and each gamepad report this frame, as Window > Input Debugger shows: {keyboard: [keys held], mouse: \
               {buttons, cursor, motion, scroll}, gamepads: [{name, left_stick, right_stick, dpad, left_trigger, \
               right_trigger, buttons}]}), playing, game_focus}. Values move while playing with the Game view focus: press keys with editor.ui_key \
               (hold_frames) and read them here to check a game's controls without a screenshot.",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.list_assets",
        help: "List files and folders in the project's assets/ folder (or a subfolder) with their kind (model, texture, \
               scene, material, audio, script, shader, ...). Paths are relative to assets/, ready for spawn kind=model or set_material texture.",
        params_schema: schema!({
            "dir": string!("Subfolder relative to assets/ (default: the whole assets folder)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.inspect_asset",
        help: "Show a file of the assets/ folder in the Inspector, as a click on it in the Assets panel does (clears the \
               object selection and brings the Inspector to front). A model (.fbx, .glb, .gltf) shows its Import Settings \
               (tabs Model, Rig, Animation, Materials) and the live preview pane; click the tabs and clips with \
               editor.ui_click, drag a model from the Assets panel onto the preview with editor.ui_drag, and read the preview \
               with editor.preview_state. Returns {inspected, model}.",
        params_schema: schema!({
            "path": string!("The file, relative to assets/ (e.g. 'models/creature_wolf.fbx')."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.create_asset",
        help: "Create a data asset file (Unity's ScriptableObject): a value of a game's own Rust type (registered with \
               app.register_data_asset::<T>()) saved at path (relative to assets/; '.asset.ron' is added when missing). \
               type is the type's short name or full path (editor.data_asset without a path lists the types and their \
               defaults); value (reflect JSON, as editor.set_component takes) is merged into the type's default. \
               Components point at the file with a DataRef<T> field: set it with editor.set_component, e.g. value \
               {\"tuning\": {\"path\": \"data/arena_tuning.asset.ron\"}}. Fails when the file exists. Returns {path, type, value}.",
        params_schema: schema!({
            "type": string!("The data asset type: short name (e.g. 'ArenaTuning') or full type path."),
            "path": string!("The new file, relative to assets/ (e.g. 'data/weapons.asset.ron')."),
            "value": any!("Fields to set (reflect JSON, merged into the type's default)."),
        }, required: ["type", "path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.data_asset",
        help: "Read or change a data asset file (*.asset.ron, Unity's ScriptableObject). With path: {path, type, value \
               (reflect JSON), notes (fields the file lacked or no longer has)}. With value too: it is merged into the \
               file's value (as editor.set_component merges), the file is written at once and every component pointing at \
               it gets the new values, also while playing (a file edit, not an undo step). Without path: {types: [{name, \
               type_path, default}]}, the data asset types this editor knows (a game registers its own with \
               app.register_data_asset::<T>()).",
        params_schema: schema!({
            "path": string!("The file, relative to assets/ (e.g. 'data/arena_tuning.asset.ron'). Leave out to list the types."),
            "value": any!("Fields to change (reflect JSON, merged into the file's value)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.preview_state",
        help: "What the Inspector's model preview shows: {shown (rendering this frame), inspected (the model file the \
               Inspector shows), model (the model in the preview: the inspected one or one dropped on the clip preview), \
               ready, error, size, orbit: {yaw, pitch, zoom}, clip: null or {name, source_model, retargeted, bound, time, \
               duration, playing, speed, looped, fps, readout (Unity's \"0:12 (50.0%) Frame 12\")}}. A clip plays while the \
               Animation tab has one picked.",
        params_schema: schema!(),
        mutates: false,
    },
    // --- Play mode --------------------------------------------------------------
    MethodSpec {
        name: "editor.play",
        help: "Enter Play mode (run the game's systems on a copy of the scene) or resume when paused. Scene edits made \
               during play are discarded by editor.stop.",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.pause",
        help: "Pause Play mode (time stops; use editor.step to advance frame by frame).",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.stop",
        help: "Leave Play mode and restore the scene as it was before editor.play.",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.step",
        help: "While paused in Play mode, advance the simulation by one frame.",
        params_schema: schema!(),
        mutates: false,
    },
    // --- History ----------------------------------------------------------------
    MethodSpec {
        name: "editor.undo",
        help: "Undo the last scene change (each mutating editor.* call, or a whole editor.batch, is one step).",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.redo",
        help: "Redo the last undone change.",
        params_schema: schema!(),
        mutates: false,
    },
    // --- Diagnostics ------------------------------------------------------------
    MethodSpec {
        name: "editor.logs",
        help: "Recent log lines from the editor and game: [{seq, level, target, message}] plus next_seq. Pass since = \
               the previous next_seq to get only new lines. Check after play or when something fails.",
        params_schema: schema!({
            "since": integer!("Only lines with a sequence number greater than or equal to this (use next_seq from the previous call)."),
            "level": enumeration!("Minimum level (default info).", ["error", "warn", "info", "debug"]),
            "limit": integer!("Maximum lines, newest kept (default 100)."),
            "filter": string!("Case-insensitive substring of the message or target."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.systems",
        help: "List schedules and their systems (game systems by default). Useful to check that game code is \
               registered and running.",
        params_schema: schema!({
            "schedule": string!("Only this schedule, e.g. 'Update' or 'FixedUpdate'."),
            "filter": string!("Case-insensitive substring of the system name."),
            "include_engine": boolean!("Also list Bevy/editor systems. Default false."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.resources",
        help: "List resources (game resources by default) and optionally their values in reflect JSON. Change one \
               with the built-in world.mutate_resources through bevy_rpc.",
        params_schema: schema!({
            "filter": string!("Case-insensitive substring of the type name."),
            "include_engine": boolean!("Also list Bevy/editor resources. Default false."),
            "values": boolean!("Include each resource's value (reflect JSON). Default false."),
        }),
        mutates: false,
    },
    // --- UI / build -------------------------------------------------------------
    MethodSpec {
        name: "editor.set_view",
        help: "Switch the main view between the Scene view (editor camera, gizmos) and the Game view (the game's own \
               camera, as the player sees it). aspect sets the Game view size like Unity's aspect menu; the game \
               camera renders letterboxed into it and screenshot (region viewport) captures exactly that image. \
               Returns {view, aspect}.",
        params_schema: schema!({
            "view": enumeration!("Which view to show.", ["scene", "game"]),
            "aspect": string!("Game view size: 'free', a ratio such as '16:9' or '9:16', or a resolution such as '1920x1080' (shown 1:1 when it fits, scaled down otherwise)."),
        }, required: ["view"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.profiler",
        help: "Frame profiler: FPS, average / worst-1% / max frame time, main-world CPU time per schedule phase (First, PreUpdate, Update, PostUpdate, Last...) and the time spent waiting between frames (render world, GPU, vsync), GPU/CPU time per render pass, the 25 most expensive systems (systems: [{system, avg_ms, peak_ms, runs}], see systems_note; the first call switches per-system timing on for 10 s, so call twice), the editor UI's own cost and its split by panel (editor_ui_parts: [{part, ms}], e.g. Hierarchy, Inspector, 'Menu bar, toolbar', 'Status bar', Dialogs, Actions), the Rhai scripts' split while playing (scripts: {snapshot_ms, run_ms, apply_ms, snapshot_entities, scripted_entities}), the shadow-casting lights and the shadow maps they render per frame (shadows: {point_lights, spot_lights, directional_lights, shadow_maps}; a point light renders 6), window_focused (an unfocused editor normally runs at ~20 FPS; while timing is on it runs at full speed, so wait ~3 s after the first call before trusting fps), world/asset counts and the undo history's size (undo_history: {steps, bytes}). Use it to find what makes a game or the editor slow.",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.save_preset",
        help: "Save a component's values as a preset (Unity's Presets): assets/presets/<Component>.preset.ron, or path. \
               The file is untyped reflect RON naming its component. Returns {path, component}.",
        params_schema: schema!({
            "entity": entity!("The object to take the values from."),
            "component": string!("Short name or type path, e.g. UiButton or editor_game_ui::UiButton."),
            "path": string!("Where to write it, relative to assets/ (optional).")
        }, required: ["entity", "component"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.apply_preset",
        help: "Apply a preset file to objects that have its component: their values become the preset's (one undo \
               step; nothing links back to the file). Returns {applied, component}.",
        params_schema: schema!({
            "path": string!("The preset, relative to assets/, e.g. presets/UiButton.preset.ron."),
            "entity": entity!("One object."),
            "entities": any!("Several objects (an array of ids or names).")
        }, required: ["path"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.player_prefs",
        help: "The editor's player prefs (Unity's PlayerPrefs; <project>/.editor/player_prefs.ron, apart from a built \
               game's, which live in the user's data folder): what scripts keep with prefs_set, and the player's \
               rebound controls under input.binding_overrides. Returns {file, values, unsaved}; clear=true empties \
               them (Edit > Clear All PlayerPrefs).",
        params_schema: schema!({ "clear": boolean!("Delete every value (and save).") }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.physics_debug",
        help: "The Physics Debugger (Window > Physics Debugger, Unity's Physics Debugger): what the Scene view draws \
               (settings: show_colliders and its filters show_static / show_dynamic / show_kinematic / show_triggers / \
               show_sleeping, show_contacts for contact points and normals while playing), the simulation's size (stats: \
               dynamic / kinematic / static / sleeping bodies, colliders, triggers, pairs with overlapping bounds, \
               touching pairs, contact points, joints; zero while editing) and, with entity, that body's state (body: \
               kind, mass, center_of_mass, world_center_of_mass, inertia_tensor, inertia_tensor_rotation, \
               linear_velocity, speed, angular_velocity, sleeping, colliders, contacts: \
               [{other, points, impulse, penetration}] hardest push first; null when it has no simulated body).",
        params_schema: schema!({
            "entity": entity!("A body, or one of its colliders (optional)."),
            "settings": any!("Object of the draw settings to change, e.g. {show_contacts: true}.")
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.physics_debug_query",
        help: "Physics Debugger > Queries (Unity's): the debugger's own ray or shape cast, drawn in the Scene view until the \
               next cast or clear, plus recording of the queries scripts and game code make. Cast settings (kept between \
               calls): shape ray|sphere|box|capsule, radius, half_extents (or size), rotation (box, Euler degrees), height \
               (capsule: between its end spheres' centers, upright), origin, direction, max_distance, all (every hit, \
               nearest first; else the nearest), layers, triggers. origin (or cast: true) casts now, through colliders \
               (Edit mode: built from Collider3d; Play: the live ones). record_script_queries: true draws every raycast, \
               shape cast and overlap scripts and Rust game code make for frames frames (default 30). tool: true turns \
               on the Scene view tool (a click casts from the camera through the cursor; press on a surface and drag to \
               cast from there toward the release; works with editor.ui_click / ui_drag). Returns {settings, cast, hits \
               (this call's: [{entity, body, point, normal, distance, hitbox}]), result {kind, source, origin, direction, \
               max_distance, hit, hits}, tool, recording {on, frames, shown, dropped, recent: newest 20 [{kind, source, \
               origin, direction, hit, hits, overlapped, frames_ago}]}}.",
        params_schema: schema!({
            "shape": enumeration!("What to cast (kept).", ["ray", "sphere", "box", "capsule"]),
            "origin": vec3_or_entity!("Start: [x, y, z] or an object (its position). Giving it casts now."),
            "direction": vec3!("Direction (any length)."),
            "max_distance": number!("How far (default 100)."),
            "radius": number!("Sphere or capsule radius."),
            "half_extents": vec3!("Box half size."),
            "size": vec3!("Box full size (instead of half_extents)."),
            "rotation": vec3!("Box rotation, Euler degrees [pitch, yaw, roll]."),
            "height": number!("Capsule: distance between its end spheres' centers."),
            "all": boolean!("Every hit along the way (default true), not just the nearest."),
            "layers": r#"{"type":["array","string"],"items":{"type":"string"},"description":"Only these layers, or 'all' to include Ignore Raycast too."}"#,
            "triggers": enumeration!("Trigger colliders: use_global (Project Settings > Physics > Queries Hit Triggers), ignore or collide.", ["use_global", "ignore", "collide"]),
            "cast": boolean!("Cast now with the kept settings (default: only when origin is given)."),
            "clear": boolean!("Forget the drawn result."),
            "record_script_queries": boolean!("Show script queries on or off."),
            "frames": integer!("How many frames a recorded query stays drawn (1-600)."),
            "tool": boolean!("Turn the Scene view cast tool on or off (opens the Physics Debugger).")
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.body_info",
        help: "A rigid body's simulated state while playing (Unity's Rigidbody Info foldout, also shown on the \
               RigidBody3d card in the Inspector): kind, mass, speed, linear_velocity, angular_velocity (rad/s), \
               inertia_tensor (principal moments, kg m2) and inertia_tensor_rotation (Euler degrees), center_of_mass \
               (local), world_center_of_mass, sleeping, colliders, contacts. An error while editing or for an object \
               without a body.",
        params_schema: schema!({
            "entity": entity!("A body, or one of its colliders.")
        }, required: ["entity"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.physics_apply",
        help: "Push a dynamic rigid body while playing (the Inspector's Apply row; Unity's Rigidbody.AddForce / \
               AddRelativeForce / AddForceAtPosition / AddTorque / AddRelativeTorque / AddExplosionForce). mode (Unity's \
               ForceMode): force (default; mass counts) and acceleration (mass ignored) act for duration seconds of \
               physics time (default 1, the Inspector's Duration; 0: the next physics step; with at_point: one step), \
               impulse (at once, mass counts) or velocity_change (at once, mass ignored). Give force and / or torque \
               ([x, y, z], world space; relative: true for the body's own space), at_point (world point the force acts \
               at, so it also turns the body) or explosion {force, center, radius, upwards_modifier} (Unity's: it acts at \
               the point of the body's colliders closest to the center, so an off-centre blast also turns it; full force \
               at the center fading to none at radius, measured to that point; radius 0 = everywhere). Kinematic and \
               static bodies take no forces (an error). Returns {applied, mode, body (as editor.body_info, right after: \
               impulses already show)}.",
        params_schema: schema!({
            "entity": entity!("The body (or one of its colliders)."),
            "mode": enumeration!("Unity's ForceMode (default force).", ["force", "acceleration", "impulse", "velocity_change"]),
            "force": vec3!("Force vector."),
            "torque": vec3!("Torque vector."),
            "relative": boolean!("force and torque are in the body's own space (default false)."),
            "at_point": vec3!("World point the force acts at (AddForceAtPosition)."),
            "duration": number!("Seconds force / acceleration act (default 1; 0: one physics step)."),
            "explosion": any!("{force: number, center: [x, y, z], radius: number, upwards_modifier: number} (Unity's AddExplosionForce).")
        }, required: ["entity"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.navmesh_bake",
        help: "Bake the NavMesh of a NavMeshSurface (Unity's AI Navigation Bake), or of every surface when entity is \
               omitted, and save it to the surface's data file (default <scene folder>/<scene>.navmesh in assets/; \
               built games load it). Recast's polygons: convex, up to 6 corners, few and big on open ground, with \
               detail heights over uneven ground. The surface's settings (agent_radius, agent_height, max_slope, \
               step_height, cell_size, cell_height, min_region_area, collect All/Children, use_geometry \
               RenderMeshes/PhysicsColliders, include_layers, and Unity's Generate Links: generate_links, drop_height, \
               jump_distance, plus jump_up_height: drops no higher than it get links both ways) are its component fields \
               (editor.set_component NavMeshSurface). Objects with a non-Static RigidBody3d, a CharacterController3d, a \
               NavMeshAgent or a NavMeshObstacle are left out; a NavMeshModifier ignores an object or gives its surfaces \
               an area (Not Walkable, Jump, or a project area: editor.set_project_settings {navigation: {areas: [{name, \
               cost}]}}), a NavMeshModifierVolume does it for a box (spawn kind 'navmesh_modifier_volume'). Make a \
               surface with editor.spawn {kind: 'navmesh_surface'} (GameObject > AI > NavMesh Surface). Edit mode only. \
               Returns {baked: [{entity, file, polygons, vertices, regions, links (generated), walkable_cells, area, \
               triangles, objects, volumes, moving_left_out, meshes_loading, unknown_areas, grid, milliseconds}]}.",
        params_schema: schema!({
            "entity": entity!("The NavMeshSurface to bake (default: all).")
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.navmesh_path",
        help: "A path along the loaded NavMesh (Unity's NavMesh.CalculatePath): A* over its polygons and off-mesh \
               links (generated drops and jumps, NavMeshLink objects: spawn kind 'navmesh_link'), each meter times its \
               area's cost, then the straightest line through them. from / to are points or objects (their position); \
               each end snaps to the nearest point on the mesh. Answers 'can an agent get from A to B, and does it need \
               a jump or a drop'. Returns {found, path: [[x, y, z]...] corners from start to end, corners, length, links: \
               [{index (path[index] is the link's start, path[index + 1] its end), start, end, kind generated|placed, \
               object, area, bidirectional, motion Jump|Straight, drop}], from_on_mesh, to_on_mesh} (found false and an \
               empty path when the end can't be reached).",
        params_schema: schema!({
            "from": vec3_or_entity!("Start: [x, y, z] or an object."),
            "to": vec3_or_entity!("End: [x, y, z] or an object."),
            "avoid_areas": any!("Optional array of area names the path never crosses (an agent's avoid_areas), e.g. ['Jump'].")
        }, required: ["from", "to"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.navmesh_info",
        help: "The scene's NavMeshSurfaces and their baked meshes (file, loaded, outdated (baked by an older version), \
               polygons, vertices, regions, area, carved (carving obstacles stand on it), links: every off-mesh link on it, bounds, \
               settings, state: baking / baked / {failed}), the NavMeshAgents (status Idle / Pending / Following / OnLink \
               / Arrived / Unreachable, destination, remaining_distance, has_path, on_link {start, end, elapsed, \
               duration}, stopped, path, path_links; live while playing), the NavMeshObstacles (shape, carve, carving: \
               not carving / waiting / carved), the NavMeshLink objects (start, end, activated, area, connected_surfaces), \
               the project's areas [{index, name, cost}] and Window > AI > Show NavMesh (show: true draws every baked \
               mesh, its links, obstacles and volumes in the Scene view, else only the selected ones). With point: \
               whether it is on the mesh and the nearest point on it.",
        params_schema: schema!({
            "show": boolean!("Turn Show NavMesh on or off."),
            "point": vec3_or_entity!("A point (or object) to test against the mesh.")
        }),
        mutates: false,
    },
    // --- Particle systems ----------------------------------------------------------------
    MethodSpec {
        name: "editor.particles",
        help: "Drive a ParticleSystem (Unity's Particle System) and the particle systems below it: action play (start, or \
               resume a paused one), pause, stop (stop emitting; clear, default true, also removes the live particles at \
               once), restart (clear and play from the start), emit (count particles now, default 10), clear (remove the live \
               particles). While editing this is the Scene view's preview (as when the system is selected): it simulates \
               until the selection changes, is never saved and doesn't mark the scene changed; while playing it drives the \
               running game. Make a system with editor.spawn {kind: 'particle_system'} or a preset kind (particle_fire, \
               particle_smoke, particle_sparks, particle_explosion, particle_muzzle_flash, particle_dust_impact, \
               particle_magic_swirl, particle_firework, particle_torch, particle_debris; a force field: \
               particle_force_field) and edit its modules with editor.set_component {component: 'ParticleSystem', value: \
               {emission: {bursts: [...]}, collision: {enabled: true}}} (curves are {Constant: 5.0}, \
               {RandomBetweenTwoConstants: {min, max}} or {Curve: {multiplier, curve: {keys: [{time, value, in_tangent, \
               out_tangent}]}}}). Returns what editor.particles_info returns, after the action.",
        params_schema: schema!({
            "entity": entity!("The object with the ParticleSystem ('id' works too)."),
            "action": enumeration!("What to do.", ["play", "pause", "stop", "restart", "emit", "clear"]),
            "count": integer!("emit: how many particles (default 10)."),
            "clear": boolean!("stop: also remove the live particles at once (default true; false lets them finish)."),
            "children": boolean!("Also act on the particle systems below it (default true)."),
            "speed": number!("While editing: the Scene view preview's playback speed (1 = normal, 0..10).")
        }, required: ["action"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.particles_info",
        help: "A ParticleSystem's live state: {entity, simulating (false while editing unless it is previewed: select it or \
               call editor.particles play), state playing / paused / stopping / stopped, alive (live particles), time \
               (seconds since it started), cycle_t (0..1 through its duration), preview_speed (while editing), modules {main, \
               emission, shape, velocity_over_lifetime, ...: enabled}, render_mode, vertices (of the particles' mesh this \
               frame), mesh_ready (Render Mode Mesh: its mesh is read), trail_vertices and trail_points (Trails), lights \
               (point lights showing, Lights module), force_fields (Particle System Force Fields acting on it, External \
               Forces), children: [the same for each particle system below it], alive_total}.",
        params_schema: schema!({
            "entity": entity!("The object with the ParticleSystem ('id' works too).")
        }),
        mutates: false,
    },
    // --- Scene queries (building a level) ------------------------------------------
    MethodSpec {
        name: "editor.raycast",
        help: "What a ray hits in the scene (Unity's Physics.Raycast, for placing things: where is the floor under x, z?). \
               Colliders (Collider3d, character controllers; in Edit mode built from their components, in Play the live \
               ones) and, with meshes (default true), the render meshes of objects without a collider (their layer counts \
               as Default). Respects the project's layers: by default every layer but Ignore Raycast; triggers are passed \
               through unless include_triggers. exclude passes through objects and everything below them. Returns {hit, \
               entity {id, name}, body (its rigid body or null), point, normal, distance, source: collider or mesh}, or \
               {hit: false}. An object moved in the same editor.batch is seen by its collider at once, by its mesh from \
               the next frame.",
        params_schema: schema!({
            "origin": vec3_or_entity!("Start: [x, y, z] or an object (its position)."),
            "direction": vec3!("Direction (any length; default [0, -1, 0], straight down)."),
            "max_distance": number!("How far (default 1000)."),
            "layers": r#"{"type":["array","string"],"items":{"type":"string"},"description":"Only these layers (names from Project Settings > Physics), or 'all' to include Ignore Raycast too."}"#,
            "include_triggers": boolean!("Hit trigger colliders too (default false)."),
            "triggers": enumeration!("Instead of include_triggers: use_global (Project Settings > Physics > Queries Hit Triggers), ignore or collide.", ["use_global", "ignore", "collide"]),
            "exclude": entities!("Objects to pass through (with their children)."),
            "meshes": boolean!("Also hit render meshes of objects without a collider (default true).")
        }, required: ["origin"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.overlap",
        help: "What is inside a shape (Unity's Physics.OverlapSphere / OverlapBox / OverlapCapsule): is this spawn point \
               inside a wall, does this crate touch the ramp? shape sphere (center, radius), box (center, half_extents or \
               size, rotation in Euler degrees) or capsule (point1, point2: its end spheres' centers, radius). Colliders \
               are tested exactly; with meshes (default true) objects without a collider count when their mesh bounds \
               touch the shape's bounds. Layers, include_triggers (default false) and exclude as editor.raycast. Returns \
               {count, entities: [{id, name, by: collider or bounds}]}.",
        params_schema: schema!({
            "shape": enumeration!("The shape (default sphere).", ["sphere", "box", "capsule"]),
            "center": vec3!("Sphere or box center."),
            "radius": number!("Sphere or capsule radius."),
            "half_extents": vec3!("Box half size."),
            "size": vec3!("Box full size (instead of half_extents)."),
            "rotation": vec3!("Box rotation, Euler degrees [pitch, yaw, roll] (default none)."),
            "point1": vec3!("Capsule: center of one end sphere."),
            "point2": vec3!("Capsule: center of the other end sphere."),
            "layers": r#"{"type":["array","string"],"items":{"type":"string"},"description":"Only these layers, or 'all' to include Ignore Raycast too."}"#,
            "include_triggers": boolean!("Count trigger colliders too (default false)."),
            "triggers": enumeration!("Instead of include_triggers: use_global (Project Settings > Physics > Queries Hit Triggers), ignore or collide.", ["use_global", "ignore", "collide"]),
            "exclude": entities!("Objects to leave out (with their children)."),
            "meshes": boolean!("Also objects without a collider, by their mesh bounds (default true).")
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.shape_cast",
        help: "Move a shape along a direction and see what it meets (Unity's Physics.SphereCast / CapsuleCast / BoxCast, \
               and with all: true SphereCastAll / CapsuleCastAll / BoxCastAll): will this crate fit through the door, \
               where does a character-sized capsule land? shape sphere (center or origin, radius), box (center or \
               origin, half_extents or size, rotation in Euler degrees) or capsule (point1, point2: its end spheres' \
               centers, radius). Colliders only (Edit mode: built from Collider3d; Play: the live ones). A collider \
               the shape starts in is hit at distance 0. Layers, include_triggers / triggers (default: ignore) and \
               exclude as editor.raycast. Returns {hit, count, nearest, hits: [{entity, body, point (on the collider), \
               normal, distance (how far the shape moved), hitbox}] nearest first}.",
        params_schema: schema!({
            "shape": enumeration!("The shape.", ["sphere", "box", "capsule"]),
            "center": vec3!("Sphere or box start (its center)."),
            "origin": vec3_or_entity!("Same as center: [x, y, z] or an object (its position)."),
            "radius": number!("Sphere or capsule radius."),
            "half_extents": vec3!("Box half size."),
            "size": vec3!("Box full size (instead of half_extents)."),
            "rotation": vec3!("Box rotation, Euler degrees [pitch, yaw, roll] (default none)."),
            "point1": vec3!("Capsule: center of one end sphere."),
            "point2": vec3!("Capsule: center of the other end sphere."),
            "direction": vec3!("Direction (any length; default [0, -1, 0], straight down)."),
            "max_distance": number!("How far (default 1000)."),
            "all": boolean!("Every collider along the way, nearest first (default false: only the nearest)."),
            "layers": r#"{"type":["array","string"],"items":{"type":"string"},"description":"Only these layers, or 'all' to include Ignore Raycast too."}"#,
            "include_triggers": boolean!("Hit trigger colliders too (default false)."),
            "triggers": enumeration!("Instead of include_triggers: use_global, ignore or collide.", ["use_global", "ignore", "collide"]),
            "exclude": entities!("Objects to pass through (with their children).")
        }, required: ["shape"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.bounds",
        help: "An object's world-space bounding box with everything below it (Unity's Renderer.bounds and \
               Collider.bounds together): {min, max, center, size, renderers {min, max, count} or null, colliders \
               {min, max, count} or null}; {empty: true, position} when it has no mesh or collider. Worked out from the \
               transforms as they are now (a move in the same editor.batch counts).",
        params_schema: schema!({
            "entity": entity!("The object to measure.")
        }, required: ["entity"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.drop_to_ground",
        help: "Move objects down (or up, when sunk in) onto the surface below them, like the Scene view's End key (Move \
               To Ground in the Ctrl+K command list): the bottom of each object's bounds lands on the highest collider or \
               mesh under its footprint; it passes through itself, its children and triggers. align_to_normal also tilts \
               it so its up follows the surface (a crate on a ramp). Default: the selected objects. One undo step. \
               Returns {moved, objects: [{entity, from, to, moved, ground, point, normal} or {..., reason}]}; it fails \
               when nothing could move.",
        params_schema: schema!({
            "entities": entities!("The objects (default: the selection)."),
            "entity": entity!("One object (instead of entities)."),
            "align_to_normal": boolean!("Tilt each object to the surface it lands on (default false)."),
            "max_distance": number!("How far below to look (default 1000).")
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.place_between",
        help: "Stretch an object between two points (beams, ramps, rails, bridges): its forward (-Z) runs from from to \
               to, its up stays as close to world up as the slope allows, and its Z scale makes it exactly as long (from \
               its mesh's own size, so a 1 m cube gets scale.z = the distance). thickness / width set its size along its \
               up / across in world units. anchor center puts its middle on the line, top its top face (walk up a ramp \
               from from to to). Works for children too. Returns {entity, position, rotation, scale, length} (world \
               space). editor.spawn takes the same from / to.",
        params_schema: schema!({
            "entity": entity!("The object to place."),
            "from": vec3_or_entity!("One end: [x, y, z] or an object."),
            "to": vec3_or_entity!("The other end."),
            "thickness": number!("Size along its up axis, world units (default: as it is)."),
            "width": number!("Size across, world units (default: as it is)."),
            "anchor": enumeration!("center (default) or top.", ["center", "top"])
        }, required: ["entity", "from", "to"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.show_tab",
        help: "Open (or bring to front) an editor panel, e.g. before a window screenshot: the Profiler (frame timings per schedule, editor UI cost, entity and asset counts), the Code tab, the Systems list, the Console.",
        params_schema: schema!({ "tab": enumeration!("Which panel (resources: Project Settings' Resources page).", ["scene", "hierarchy", "inspector", "assets", "console", "systems", "resources", "profiler", "physics_debugger", "input_debugger", "code", "code_map", "project_settings", "animator", "scatter_brush", "shader_graph", "audio_mixer", "lighting", "animation"]) }, required: ["tab"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.open_animator",
        help: "Open the Animator window (Unity's Animator: an Animator Controller as a node graph) on a controller file \
               or on an object's Animator, and bring it to front. While an object with an Animator is selected the \
               window shows that one's controller instead. Returns {controller, object}; the graph is drawn from the \
               next frame (read it with editor.animator_graph). \
               layer shows that layer's state machine; blend_tree opens that state's blend tree view (a 1D line or 2D plane of its motions).",
        params_schema: schema!({
            "path": string!("Controller file relative to assets/, e.g. 'animators/fox.animator.ron'."),
            "entity": entity!("Or: an object with an Animator (its controller; its live state shows while it runs)."),
            "layer": any!("The layer to show: its index (0 = Base Layer) or name (default: the one shown last)."),
            "blend_tree": string!("A state of that layer whose Motion is a blend tree: open its tree view (empty string: back to the state machine)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.animator_graph",
        help: "The Animator window's graph as drawn last, in pixels of an editor.screenshot region=window image (for \
               editor.ui_click / ui_drag / ui_scroll): {controller, object, visible, canvas, zoom, nodes: [{kind: \
               state|entry|any_state|exit, name, clip (its Motion: a reference 'model path#clip name', or an older \
               plain name of the object's own clip), clip_label, default, selected, current, rect [x, y, w, h], \
               center [x, y], position (graph units), saved_position}], transitions: [{from, to, transitions (indices in \
               the file), count, selected, in_progress, point (click here to select it), start, end, self_loop}], \
               selection, gesture (idle|drag|box_select|make_transition), renaming, default_state, parameters {name: \
               {type, value}} (live values while its Animator runs), live {state, state_time, crossfading, transition} \
               or null, problems}. Drive it like a user: click a node or a transition point to select it (the \
               Inspector shows it), right-click a node (button right) for Make Transition / Set as Layer Default State \
               / Rename / Delete then click the menu item by text, right-click empty canvas for Create State (Empty, \
               or From Clip... which opens the clip picker), ui_drag a clip row (or a model) from the Assets panel \
               onto the canvas to make a state that plays it, drag a node center to move it, middle-drag to pan, \
               ui_scroll over it to zoom, ui_key Delete / F2 / Escape. \
               Layers: layer (the index shown), layers [{index, name, weight, blending, mask, rect (its row in the Layers panel), selected}]; a state node has motion (clip or blend_tree); live has layers [{name, weight, state, state_time, crossfading}]. Double-click a blend-tree state to open its tree view: then tree {state, path, kind, parameter, parameter_y, point [x, y] (the parameters now: live, else the preview point), children [{label, clip, threshold, position, weight, rect, dot [x, y]}], plane (the 1D line or 2D plane rect), back (the Base Layer link rect)}.",
        params_schema: schema!({
            "path": string!("Open this controller first if the window shows another (then call again after a frame)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.clip_choices",
        help: "The animation clip picker's list (the round button of a clip field: an Animator state's Motion, \
               ModelAnimation.clip), in order: the clips of the models the clip plays on first (an object's own \
               model, or the models of the objects using a controller), then every other model file in the project \
               by path (clips-only files such as run.anim.glb too). Returns {own_models, groups: [{model, file, own, \
               imported, clips: [{name, label, reference}]}], references (every pickable reference in list order), \
               controller, states: [{state, motion: {clip, text (as the field shows it), warning, fix}}] for the \
               controller, model_animation (the object's ModelAnimation clip, the same way) or null}. A warning's \
               fix is the reference the field's Fix button sets. Drive the picker itself with editor.ui_click on \
               the field's button, then the clip row (double: true) or ui_key Enter.",
        params_schema: schema!({
            "entity": entity!("An object: its own model's clips come first; with an Animator, its controller's states are checked against this model."),
            "controller": string!("Or: an Animator Controller file relative to assets/, e.g. 'animators/wolf.animator.ron' (the models of the objects using it come first)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.set_state_motion",
        help: "Set an Animator state's Motion (its clip) in a controller file, one undo step, as picking or dropping \
               a clip on the field does. A clip is stored as a reference 'model path#clip name', e.g. \
               'models/creature_wolf_corrupted.fbx#WolfCorrupted_Rig|idle': it plays on any model, retargeted when the object shows another model. Give clip as a full reference, or the \
               clip's name with model; or fix: true to apply the field's suggested fix (a plain clip name the \
               objects' models lack becomes the reference to the one model that has it). Returns {controller, state, \
               motion: {clip, text, warning, fix}}. \
               layer picks the state in another layer; blend_tree (instead of clip) makes the Motion a blend tree: {kind: Simple1D, SimpleDirectional2D, FreeformDirectional2D or FreeformCartesian2D, parameter, parameter_y, children: [{clip (a reference, or a name with model) or tree: {...}, threshold, position: [x, y], time_scale}], automate_thresholds: [min, max], compute_positions: radius}; a clip replaces a blend tree.",
        params_schema: schema!({
            "path": string!("Controller file relative to assets/, e.g. 'animators/wolf.animator.ron'."),
            "entity": entity!("Or: an object with an Animator (its controller)."),
            "state": string!("The state's name, e.g. 'Idle'."),
            "clip": string!("A reference 'models/x.fbx#Run', or with model the clip's name in that model ('run' also finds an FBX take named 'Armature|run')."),
            "model": string!("The model the clip comes from, relative to assets/, e.g. 'models/creature_wolf_corrupted.fbx'."),
            "fix": boolean!("Apply the suggested fix of the state's clip (see editor.clip_choices) instead of clip."),
            "layer": any!("The state's layer: its index (0 = Base Layer, the default) or name."),
            "blend_tree": any!("Instead of clip: a blend tree object (see the help) as the state's Motion."),
        }, required: ["state"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.animator_layers",
        help: "An Animator Controller's layers (Unity's Animator layers: each its own state machine on the shared parameters, blended over the layers below by its weight, Override or Additive, limited to the bones of its Avatar Mask). action list (default), add {name, weight, blending, mask}, remove {layer} or set {layer, name, weight, blending, mask}; one undo step each. Returns {controller, layer (the added or changed index), layers: [{index, name, weight, blending, mask, default_state, states: [{name, default, motion (clip or blend_tree), clip, blend_tree, speed, looped, events}], transitions (count)}], problems}. The Base Layer is index 0 (weight always 1). Add states to a layer with editor.animator_state.",
        params_schema: schema!({
            "path": string!("Controller file relative to assets/, e.g. 'animators/fox_blend.animator.ron'."),
            "entity": entity!("Or: an object with an Animator (its controller)."),
            "action": enumeration!("What to do (default list).", ["list", "add", "remove", "set"]),
            "layer": any!("remove / set: the layer's index (1 = the first over the Base Layer) or name."),
            "name": string!("add: its name (default New Layer); set: a new name."),
            "weight": number!("0..1: how much it counts (default 1 for a new layer)."),
            "blending": enumeration!("Override (its pose replaces the ones below by its weight) or Additive (added to them).", ["Override", "Additive"]),
            "mask": string!("An Avatar Mask file (*.mask.ron, see editor.avatar_mask): the bones it drives; empty string: all bones."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.animator_state",
        help: "Add, change or remove a state of an Animator Controller layer, or add a transition to that layer; one undo step each. action add {state, clip or blend_tree, position}, set {state, new_name, clip (with model: the clip's name in that model), blend_tree (null: back to its clip), speed, looped, default: true (the layer's default state), events, root_motion: {bake_rotation, bake_position_y, bake_position_xz} (Unity's Bake Into Pose for root motion)}, remove {state} or add_transition {transition: {from: {State: name} or AnyState, to, conditions: [{parameter, test: IsTrue, IsFalse, {Greater: x}, {Less: x}, {Equals: x} or {NotEqual: x}}], duration, exit_time, can_transition_to_self}}. events replaces the state's animation events (Unity's AnimationEvent): [{time (0..1 of its motion), function (the name scripts get in fn on_anim_event(name, arg)), argument (a number or text), argument_type (Float, Int, String or None)}]. Blend trees as in editor.set_state_motion. Returns {controller, layer, state (as editor.animator_layers lists it), states, transitions, problems}.",
        params_schema: schema!({
            "path": string!("Controller file relative to assets/."),
            "entity": entity!("Or: an object with an Animator (its controller)."),
            "layer": any!("The layer: its index (0 = Base Layer, the default) or name."),
            "action": enumeration!("What to do (default set).", ["add", "set", "remove", "add_transition"]),
            "state": string!("The state's name (add: the new one's name, default New State)."),
            "new_name": string!("set: rename it (transitions follow)."),
            "clip": string!("Its Motion: a clip reference 'models/Fox.glb#Walk', or the clip's name with model."),
            "model": string!("The model the clip comes from, relative to assets/."),
            "blend_tree": any!("Its Motion as a blend tree object (see editor.set_state_motion); null turns it back to its clip."),
            "speed": number!("Playback speed (1 = normal)."),
            "looped": boolean!("Repeat its motion (Unity's Loop Time)."),
            "default": boolean!("true: make it the layer's default state."),
            "events": any!("The state's animation events: [{time, function, argument, argument_type}] (replaces them; [] clears)."),
            "position": vec2!("add: where the Animator window draws it, graph units (default: below the others)."),
            "transition": any!("add_transition: the transition object (see the help)."),
            "root_motion": any!("set: Bake Into Pose options {bake_rotation, bake_position_y, bake_position_xz} (true / false each; only given ones change)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.avatar_mask",
        help: "Read, create or change an Avatar Mask file (*.mask.ron, Unity's Avatar Mask: the bones an Animator layer drives, by path of node names from the model's top node, e.g. root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_Neck_04). create: true makes the file; model sets the model whose bone tree it shows; bones sets the included paths exactly; tick / untick add or remove bones with everything under them (as ticking in the Inspector's tree does). One undo step per change. Returns {path, created, model, bones, tree: [{path, name, depth, included}] (the model's nodes in order; a text when the model can't be read)}. Put it on a layer with editor.animator_layers {action: set, mask}.",
        params_schema: schema!({
            "path": string!("Mask file relative to assets/, e.g. 'animators/fox_head.mask.ron'."),
            "create": boolean!("Make the file when there is none."),
            "model": string!("The model whose bones it lists, relative to assets/, e.g. 'models/Fox.glb'."),
            "bones": any!("Array of bone paths: the included bones, exactly."),
            "tick": any!("Array of bone paths to include, each with its subtree."),
            "untick": any!("Array of bone paths to leave out, each with its subtree."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.anim_play",
        help: "Play (or crossfade into) a state of a running Animator's layer now, as a script's anim_play / anim_crossfade does (Unity's Animator.Play / CrossFadeInFixedTime with a layer): {entity, state, fade (seconds, 0 = cut), layer (index or name; default the Base Layer)}. The Animator must run (Play, or its preview). It takes effect on the Animator's next update: read it with editor.animator_live.",
        params_schema: schema!({
            "entity": entity!("The object with the running Animator."),
            "state": string!("The state's name in that layer."),
            "fade": number!("Crossfade seconds (0 = cut, the default)."),
            "layer": any!("The layer: its index (0 = Base Layer, the default) or name."),
        }, required: ["entity", "state"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.animator_live",
        help: "A running Animator's live view, like Unity's Animator window while playing: {entity, ready, parameters: [{name, type, value}], layers: [{index, name, weight, state, normalized_time, crossfading, from_state, transition_progress (0..1), transition, blend: [{clip, weight}] (the current state's clips, a blend tree's weights)}], root_motion: {bone, problem, velocity [x, y, z] per second, angular_speed_degrees}}. set: {parameter: value} sets parameters while it runs (numbers for Float / Int, true / false for Bool / Trigger), like the Inspector card's fields.",
        params_schema: schema!({
            "entity": entity!("The object with the Animator."),
            "set": any!("Parameter values to set while it runs: {name: value}, e.g. {Speed: 3.0, Jump: true}."),
        }, required: ["entity"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.root_motion",
        help: "Every clip of a model with its root motion, as Unity's model Import Settings > Animation shows it: {model, bone (the root motion bone measured: the highest one the clips move), clips: [{clip, reference, duration, average_velocity [x, y, z] (per second, in the clip's starting facing), speed, angular_speed_degrees, loop: {rotation_degrees, rotation_matches, position_y, position_y_matches, position_xz, position_xz_matches}}]}. An Animator with root_motion Apply moves its object by this; each state's Bake Into Pose options (editor.animator_state root_motion) keep parts in the pose. Answers still loading until the model has loaded: call again.",
        params_schema: schema!({
            "model": string!("Model file relative to assets/, e.g. 'models/Fox.glb' or an .fbx."),
            "clip": string!("Only this clip (its name, or the part after an FBX take's |)."),
        }, required: ["model"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.compute_thresholds",
        help: "Unity's blend tree Compute Thresholds: set a 1D blend tree's thresholds from each child clip's root motion (by: speed, velocity_x, velocity_y, velocity_z, angular_speed_deg or angular_speed_rad; default speed), or a 2D tree's positions (by = X, y = Y; default velocity_x and velocity_z). One undo step. {path or entity, layer, state, tree (child indices of a nested tree, default the state's own)}. Returns {controller, layer, state, changed, blend_tree}; an error names the clips whose root motion is not known yet (still loading: call again).",
        params_schema: schema!({
            "path": string!("Controller file relative to assets/."),
            "entity": entity!("Or: an object with an Animator (its controller)."),
            "layer": any!("The state's layer: index (0 = Base Layer, the default) or name."),
            "state": string!("A state whose Motion is a blend tree."),
            "tree": any!("Child indices down to a nested blend tree, e.g. [1]; default the state's own tree."),
            "by": enumeration!("1D: what each threshold is; 2D: Pos X.", ["speed", "velocity_x", "velocity_y", "velocity_z", "angular_speed_deg", "angular_speed_rad"]),
            "y": enumeration!("2D: Pos Y.", ["speed", "velocity_x", "velocity_y", "velocity_z", "angular_speed_deg", "angular_speed_rad"]),
        }, required: ["state"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.ui_layout",
        help: "Where the game's UI is on screen: every laid-out UI object (GameObject > UI objects, and with all=true \
               a game's own code-built bevy_ui nodes) back to front, as {id, name, rect: [x, y, w, h] in the game's \
               pixels from its top-left (texture pixels for UI on a world-space canvas), window_rect: the same in \
               pixels of a window screenshot while the Game view shows (else null; editor.ui_click takes these; for \
               UI on a world-space canvas the box where the game camera shows it), world_canvas: the canvas's id for \
               UI on a world-space canvas, visible, stack, navigable: keys / a gamepad can move to it, navigation: \
               for a navigable one {up, down, left, right}, the id the focus moves to that way or null (what the \
               Game view's Visualize arrows show)}, focus: the control keys and a gamepad act on ({id, name, shown: \
               its outline shows}, or null), and visualize_navigation: whether the Game view draws those arrows. \
               Show the Game view first (editor.set_view {view: game}) to click UI.",
        params_schema: schema!({
            "name": string!("Only objects whose name contains this (any case)."),
            "all": boolean!("Also UI nodes that are not scene objects (a game's code-built UI)."),
            "visualize_navigation": boolean!("Turn the Game view's Visualize toggle on or off (arrows showing where keys and a gamepad move the UI focus)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.move_asset",
        help: "Move or rename a file or folder in assets/ (like dragging it in Unity's Project window) and update what refers to it by path: scene and prefab files (also clip fields 'model#clip' and values inside prefab overrides), materials, Animator Controllers (state and blend tree clips 'models/wolf.fbx#run' in every layer, layers' Avatar Masks), Avatar Masks, material remaps, rig settings, data assets, project.ron's startup scene, the open scene's objects and the controllers the editor has open (drafts, the Animator window). Code that names the old path is listed, not changed. The move and every rewrite it made are one undo step (editor.undo moves it back and rewrites the references back; redo moves it again). Returns {from, to, rewritten, objects, startup_scene, mentioned_in_code}.",
        params_schema: schema!({
            "from": string!("Path relative to assets/, e.g. 'scripts/old.rhai' or a folder 'textures/props'."),
            "to": string!("New path relative to assets/ (same folder = rename), e.g. 'scripts/new.rhai'."),
        }, required: ["from", "to"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.asset_uses",
        help: "Where a file or folder in assets/ is used: scene, prefab and material files that store its path \
               (used_by) and scripts or shaders whose code names it (named_in_code).",
        params_schema: schema!({ "path": string!("Path relative to assets/.") }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.delete_asset",
        help: "Delete a file or folder in assets/: it is moved to <project>/.editor/deleted/<time>/, from where it \
               can be put back. Not the open scene. Returns {moved_to, was_used_by, named_in_code}: those now show \
               it as Missing.",
        params_schema: schema!({ "path": string!("Path relative to assets/.") }, required: ["path"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.select_assets",
        help: "Select files and folders in the Assets panel, as Ctrl+clicks there would (Unity's Project window \
               multi-selection): the last one is the active one the Inspector shows (a folder shows nothing), the \
               panel comes to front and Delete / F2 / Ctrl+D act on it. Dragging one of them onto a folder then \
               moves them all, Delete deletes them all after one confirmation. Without paths it only reports. \
               Returns {selected (active last), active, sub_asset: the selected model part or null}.",
        params_schema: schema!({
            "paths": r#"{"type":"array","items":{"type":"string"},"description":"Files and folders relative to assets/, e.g. ['textures/a.png', 'textures/b.png']; [] deselects."}"#,
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.assets_rows",
        help: "The Assets panel's listing as last drawn: {folder, grid, selected, active, sub_asset, rows: [{kind \
               (folder, file, model, sub_asset), path (a part's model), selected, expanded (models), rect: [x, y, w, \
               h] in window screenshot pixels, arrow_rect (a model's open/close arrow), sub_asset: {model, kind, name, \
               clip_ref}, visible}]}. Click or drag rows with editor.ui_click / editor.ui_drag at these rects (with \
               modifiers ['ctrl'] or ['shift'] to multi-select).",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.expand_model",
        help: "Show (or hide) a model's parts under its row in the Assets panel's list view, like the arrow on a \
               model in Unity's Project window: its materials, meshes, skeleton root and every clip, each a row that \
               can be clicked (shows the model), dragged (a clip onto a clip field) or duplicated into a file of its \
               own. Shows the model's folder. Returns {path, expanded, sub_assets: [{model, kind, name, clip_ref}], \
               list_view (false: the panel shows tiles, where parts are not listed)}.",
        params_schema: schema!({
            "path": string!("Model relative to assets/, e.g. 'models/creature_wolf.fbx'."),
            "expanded": boolean!("true shows the parts (default), false hides them."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.import_files",
        help: "Import files or folders from anywhere on disk into assets/, like dropping them from the file manager \
               onto a folder of Unity's Project window: they are copied (folders with everything in them; a taken \
               name gets a number, 'rock 1.glb'), FBX models are converted right away, the Assets panel shows and \
               selects the first copy and the status bar says what happened. Returns {folder, imported: the copies \
               relative to assets/, files, fbx_imported, errors, status}.",
        params_schema: schema!({
            "paths": r#"{"type":"array","items":{"type":"string"},"description":"Absolute paths of the files and folders to import."}"#,
            "folder": string!("Folder relative to assets/ to copy into, e.g. 'models' ('' = assets/ itself; created if missing). Default: the folder the Assets panel shows."),
        }, required: ["paths"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.drop_files",
        help: "Simulate dropping files from the OS's file manager onto the editor window at window pixels (x, y), \
               as in a window screenshot: they go into the Assets panel folder drawn there (a folder in its tree, \
               or a folder row / tile in its listing), anywhere else into the folder the panel shows; then as \
               editor.import_files. Find a folder's position with editor.ui_find. Returns what editor.import_files \
               does.",
        params_schema: schema!({
            "paths": r#"{"type":"array","items":{"type":"string"},"description":"Absolute paths of the files and folders dropped."}"#,
            "x": number!("Drop position, pixels from the window's left (screenshot pixels)."),
            "y": number!("Drop position, pixels from the window's top (screenshot pixels)."),
        }, required: ["paths", "x", "y"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.model_rig",
        help: "A model's rig settings (Unity's Rig tab), stored in <model>.rig.ron next to it and shipped with \
               builds. Returns {path, rig_file, settings: {animation_type (None, Generic or Humanoid), root_node, \
               avatar, human_bones}, nodes (every node name), clips, avatar (human bone -> node the Humanoid avatar \
               uses now: the saved map, else auto-mapped from the names), avatar_mapped, missing_required}. Loads \
               the model: right after a first call it may answer 'still loading', call again.",
        params_schema: schema!({
            "path": string!("Model path relative to assets/ as the Assets panel shows it, e.g. 'models/char_grunt.fbx' or 'models/Fox.glb'."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.set_model_rig",
        help: "Change and save a model's rig settings (the Rig tab's Apply); only the given fields change. Clips \
               retargeted to or from it are built again from now on. Returns what editor.model_rig returns.",
        params_schema: schema!({
            "path": string!("Model path relative to assets/, e.g. 'models/char_grunt.fbx'."),
            "animation_type": enumeration!("Unity's Animation Type: None plays nothing; Generic matches node names; Humanoid plays through the avatar (any humanoid's clips).", ["None", "Generic", "Humanoid"]),
            "root_node": string!("Generic: the node the skeleton hangs from (e.g. the armature); empty = automatic."),
            "avatar_from": string!("Humanoid: copy the avatar of this other model (its path); empty = create it from this model."),
            "auto_map": boolean!("Fill the avatar from the node names (Mixamo, Blender, Unreal names) before applying human_bones."),
            "human_bones": any!("Object human bone -> node name, e.g. {'Hips': 'mixamorig:Hips', 'LeftHand': 'mixamorig:LeftHand'} (double quotes in real JSON); an empty name unmaps it."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.retarget_check",
        help: "Which bones match when a clip of one model plays on another (a clip reference 'source#clip', as \
               ModelAnimation.clip and Animator states store every picked clip; one of the object's own model plays \
               directly): Generic by node names, Humanoid through the avatars, \
               as the target's rig settings say. Returns {mode, matched_count, unmatched_count, matched: [[source \
               node, target node]], unmatched (animated source nodes whose motion is dropped), reference}. With \
               entity it retargets onto that spawned model object the way Play mode does. Answers 'still loading' \
               while a model loads: call again.",
        params_schema: schema!({
            "source": string!("Model the clip comes from, relative to assets/, e.g. 'models/creature_wolf_corrupted.fbx'."),
            "clip": string!("Clip name in the source model ('run' also finds 'WolfCorrupted_Rig|run') or its number."),
            "target": string!("Model the clip plays on, relative to assets/, e.g. 'models/creature_wolf.fbx'. Not needed with entity."),
            "entity": entity!("A model object in the scene to retarget onto instead of target."),
        }, required: ["source", "clip"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.model_sub_assets",
        help: "A model's sub-assets, as Unity's Project window lists them under a model: materials, embedded \
               textures, meshes, the skeleton root and the clips, sorted by name. Returns {path, sub_assets: [{kind \
               (Material, Texture, Mesh, Skeleton or Clip), name, clip_ref (clips: 'model#clip', what a clip field \
               takes)}], remap (material slot -> material file the model uses instead of its own, after Extract \
               Materials), remap_file}.",
        params_schema: schema!({
            "path": string!("Model path relative to assets/, e.g. 'models/Fox.glb' or 'models/creature_wolf.fbx'."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.duplicate_sub_asset",
        help: "Unity's Duplicate of a model's sub-asset: a standalone, editable file next to the model. A Clip \
               becomes '<clip>.anim.glb' (the model's node tree and only that clip, keys copied exactly; plays \
               and retargets like any model clip, the model's rig settings and the clip's Loop Time go along), a \
               Material a '.material.ron' (its embedded base color texture written to <model folder>/Textures), \
               a Texture a .png / .jpg. Meshes and the skeleton can't be extracted yet. Returns {file, clip_ref}.",
        params_schema: schema!({
            "model": string!("Model path relative to assets/, e.g. 'models/Fox.glb'."),
            "kind": enumeration!("What the sub-asset is (as editor.model_sub_assets lists it).", ["Clip", "Material", "Texture", "Mesh", "Skeleton"]),
            "name": string!("The sub-asset's name as editor.model_sub_assets lists it, e.g. 'Walk' or 'fox_material'."),
        }, required: ["model", "kind", "name"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.extract_materials",
        help: "Unity's Extract Materials... (model Import Settings, Materials tab): every material of the model \
               becomes a '.material.ron' in a folder (embedded base color textures go to <model folder>/Textures) \
               and the model's material slots are remapped to them (<model>.materials.ron, shipped with builds): \
               every object showing the model, and the built game, use the files, so editing one changes the \
               model. A slot already remapped to an existing file keeps it. Returns {folder, materials: [{slot, \
               file}], remap_file}.",
        params_schema: schema!({
            "path": string!("Model path relative to assets/, e.g. 'models/creature_wolf.fbx'."),
            "folder": string!("Folder relative to assets/ (created if missing). Default: <model folder>/Materials."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.extract_textures",
        help: "Unity's Extract Textures... (model Import Settings, Materials tab): every texture embedded in the \
               model is written out as a .png / .jpg (a file with the same name and bytes is reused). Returns \
               {folder, textures: [{name, file}]}.",
        params_schema: schema!({
            "path": string!("Model path relative to assets/, e.g. 'models/Fox.glb'."),
            "folder": string!("Folder relative to assets/ (created if missing). Default: <model folder>/Textures."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.texture_settings",
        help: "An image's Texture Import Settings (Unity's texture Inspector), stored in Bevy's own <image>.meta \
               file beside it, which the editor and the built game both load with (builds ship it). PNG and JPEG \
               only. Returns {path, settings_file (null: none yet, Bevy's defaults apply), settings_error, settings: \
               {texture_type, srgb, alpha_source, alpha_is_transparency, read_write, generate_mip_maps, wrap_u, wrap_v, \
               filter_mode, aniso_level, max_size}, effective (Bevy's sampler and sRGB as used), loaded {width, height, \
               format, mip_levels, bytes, line} as Bevy loaded it (null until loaded), inspector_pending (unapplied \
               Inspector edits), not_supported (Unity settings shown greyed out, with why)}.",
        params_schema: schema!({
            "path": string!("Image path relative to assets/, e.g. 'textures/grass.png'."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.set_texture_settings",
        help: "Change and apply an image's Texture Import Settings (the Inspector's Apply): only the given fields \
               change; texture_type first takes that type's defaults as in Unity (NormalMap: linear, mip maps; \
               Sprite: alpha is transparency, clamp, no mip maps). Writes <image>.meta and reloads the image, so every \
               material, sprite and UI image using it updates. Returns what editor.texture_settings returns.",
        params_schema: schema!({
            "path": string!("Image path relative to assets/, e.g. 'textures/grass.png'."),
            "texture_type": enumeration!("Texture Type.", ["Default", "NormalMap", "Sprite"]),
            "srgb": boolean!("sRGB (Color Texture); a normal map is always linear."),
            "alpha_source": enumeration!("Alpha Source.", ["None", "InputTextureAlpha", "FromGrayScale"]),
            "alpha_is_transparency": boolean!("Fill transparent pixels with their nearest visible colour."),
            "read_write": boolean!("Read/Write Enabled: keep the pixels on the CPU after upload."),
            "generate_mip_maps": boolean!("Generate Mip Maps at load."),
            "wrap_mode": enumeration!("Wrap Mode of both axes.", ["Repeat", "Clamp", "Mirror"]),
            "wrap_u": enumeration!("Wrap Mode of U only.", ["Repeat", "Clamp", "Mirror"]),
            "wrap_v": enumeration!("Wrap Mode of V only.", ["Repeat", "Clamp", "Mirror"]),
            "filter_mode": enumeration!("Filter Mode.", ["Point", "Bilinear", "Trilinear"]),
            "aniso_level": integer!("Aniso Level 1 (off) to 16; applies with Trilinear only (wgpu)."),
            "max_size": integer!("Max Size: 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192 or 16384."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.refresh",
        help: "Re-read files changed outside the editor, like Unity's Assets > Refresh: project.ron (its changes \
               are adopted), the open scene's file, the file open in the Code tab and the Assets listing. The \
               editor watches the project folder itself (the OS reports changes, also files you write with your \
               own tools; held while playing and read on Stop), so this is a fallback, e.g. for a folder the OS \
               doesn't report. Returns {project_settings_changed}.",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.build",
        help: "Package the game into <project>/build/<name>/ (saves the scene, then copies the bevy-player executable, project.ron and the assets the Scenes In Build use, see editor.build_dependencies; all of assets/ with Strip Unused Assets off) and return {exe, dir, report {strip_unused_assets, included, included_bytes, excluded, excluded_bytes, missing_scenes, summary, file (build_report.txt: every shipped file, its size and what uses it), removed_from_earlier_build}}; run=true also starts it. A project with its own Rust code ships its own player binary instead, built first with cargo (this call blocks until it is built). Standalone editor only.",
        params_schema: schema!({ "run": boolean!("Start the built game when the build succeeds. Default false.") }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.recompile",
        help: "Compile the project's Rust game code now (the toolbar's Recompile, Ctrl+R; docs/RUST_SCRIPTING.md, \
               docs/GAME_CODE.md). A changed file under src/ only makes editor.game_code's state 'changed': this \
               builds it (with Auto Recompile on, the editor does it by itself). cargo builds in the background \
               (state 'compiling', progress in the status bar, compile errors in editor.logs and \
               editor.code_errors). What happens then depends on game_code.mode. \"hot_reload\" (a project's \
               own editor, and the engine workspace's editor on a game under games/): the new code is loaded \
               into the running editor; the window, scene, selection and undo history stay, and the scene's \
               objects keep their components by type name (a new field takes its default). Poll \
               editor.game_code until compiling is false, then read last_error (null: loaded, generation went \
               up, last_reload has the build and swap times). An edit to function bodies only is an \
               incremental build of a few seconds; one that changes types or signatures is a full build of \
               the game's crates. While the game plays the build waits for Stop (pending). needs_restart: the \
               engine itself was rebuilt, restart the editor. \"restart\" (an editor with the game linked in, \
               and the stock editor on a project whose editor is not built yet): the editor restarts into the \
               new binary where it was (scene with its unsaved changes, camera, window) and the API answers \
               again on the same port after a few seconds. On failure the state is 'failed', last_error says \
               why and the code that was loaded keeps running. An error when the project has no Rust code \
               (editor.create_script makes it).",
        params_schema: schema!({
            "clean": boolean!("Hot reload only: build from scratch under a new identity, so every type of the game is made anew. For when the loaded code misbehaves in a way a fresh start would cure. Default false."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.create_script",
        help: "Create a Rust script (Assets > Create > Rust Script): src/<name>.rs with one component and the \
               system that drives it, declared with a `mod` line in src/lib.rs. `name` may be 'DoorOpener', \
               'door opener' or 'door_opener' (the file is door_opener.rs, the component DoorOpener). A project \
               without code gets its cargo package first (Cargo.toml, src/lib.rs, src/bin/editor.rs, \
               src/bin/player.rs, .cargo/config.toml). Nothing compiles yet (editor.game_code says \
               'changed'): write the script's real code into `file` with your own tools, then call \
               editor.recompile; the editor restarts with the code, and after that the component is in \
               editor.component_types (category Game) and can be added to objects. Returns {file, module, \
               component, package_created, files, game_code}. (With Auto Recompile on, every save compiles.)",
        params_schema: schema!({ "name": string!("The script's name: a Rust module name, or words / CamelCase that become one.") }, required: ["name"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.scripts",
        help: "The project's Rust scripts (the Assets panel's Scripts root, src/): {has_code, src, files: [{file \
               (absolute), rel ('src/door.rs'), module ('door', '' for lib.rs, null for src/bin/*), declared (false: \
               src/lib.rs has no `mod` line for it, so cargo doesn't compile it; right-click > Add to lib.rs), \
               components: [type paths of the game components it defines, as this editor's build knows them]}], \
               panel: {shown, folder (under src/), selected, rows: [{kind (folder, file), path, selected, declared, \
               rect: [x, y, w, h] in window screenshot pixels, visible}]} as last drawn, game_code (see \
               editor.game_code)}. show=true switches the Assets panel to the Scripts root (at `folder`), false back \
               to the assets; the rows are there from the next frame. Dragging a file row onto the Inspector, a \
               Hierarchy row or an object in the Scene view (editor.ui_drag) adds the components it defines; \
               double-click opens it in the external code editor.",
        params_schema: schema!({
            "show": boolean!("true: the Assets panel shows the Scripts root; false: the assets folder. Omitted: unchanged."),
            "folder": string!("With show=true: the folder under src/ to show, e.g. 'bin'. Default: src/ itself."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.game_code",
        help: "The project's Rust game code: {mode: hot_reload (new code is loaded into the running editor) | \
               restart (the editor restarts into a new binary), state: no_code | up_to_date | changed | \
               compiling | checking (restart mode's start-up check: Play is allowed) | compiled (built, not \
               loaded yet: hot_reload waits for Play to stop, restart mode for its window to have the focus) | \
               failed, loaded (false before the first build: the game's components show as Missing), compiling, \
               last_error, auto_recompile, kind, crate_dir, player_bin; with hot_reload also generation (goes \
               up with every load), pending (built, waiting for Play to stop), needs_restart (the engine itself \
               changed), last_reload {build_seconds, swap_seconds, systems, resources, types, objects}}; null \
               for a project without code. A changed code file makes the state 'changed' and editor.recompile \
               builds it; auto_recompile=true makes the editor compile by itself on every change (off by \
               default: the user presses Recompile when the code is ready). Play is refused while the state \
               is compiling or failed. After writing code: editor.recompile, then poll this until compiling is \
               false: 'up_to_date' with generation one higher (in restart mode the API is away for a few \
               seconds first), or 'failed' with the errors in editor.code_errors.",
        params_schema: schema!({ "auto_recompile": boolean!("Compile by itself when a code file changes, for this session. Default false; omitted: unchanged.") }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.preferences",
        help: "The user's own editor preferences (Edit > Preferences…), the same for every project: one file, \
               %APPDATA%/BevyEditor/preferences.ron (~/.config/BevyEditor/ elsewhere). Returns {external_editor: \
               vscode | cursor | system_default | custom, custom_command (null unless custom), auto_recompile, \
               program (VS Code's / Cursor's command found on this computer, null when not found or not those), \
               file}. Given values are changed and saved first; omitted ones stay. external_editor is the External \
               Script Editor: what a double-click on a compile error in the Console, the Code tab's Open \
               Externally button and Assets > Open Rust Project start (VS Code / Cursor at the line: code -g \
               file:line:column). auto_recompile is the saved Auto Recompile, applied to editor.game_code now and \
               at every start (editor.game_code's own auto_recompile changes this session only). Never starts a \
               program.",
        params_schema: schema!({
            "external_editor": enumeration!("The External Script Editor. 'custom' needs custom_command (or keeps the one it had).", ["vscode", "cursor", "system_default", "custom"]),
            "custom_command": string!("The custom editor's command line: {file}, {line}, {column} and {project} are replaced, double quotes group words; without {file} the file goes last. E.g. 'nvim-qt +{line} {file}'. Given alone it switches to custom."),
            "auto_recompile": boolean!("Compile the game code by itself when a code file changes (saved; default false: Recompile is pressed)."),
        }),
        mutates: false,
    },
    // --- Batching ---------------------------------------------------------------
    MethodSpec {
        name: "editor.batch",
        help: "Run several editor.* calls in one request, in order, as ONE undo step. Returns [{ok: result} | \
               {error: message}] per command. Stops at the first error unless continue_on_error=true. Use it for \
               multi-step edits like building a small scene.",
        params_schema: schema!({
            "commands": r#"{"type":"array","description":"Calls to run in order, e.g. [{'method': 'editor.spawn', 'params': {'kind': 'cube'}}] (with double quotes in real JSON).","items":{"type":"object","properties":{"method":{"type":"string","description":"An editor.* method name."},"params":{"type":"object","description":"That method's params."}},"required":["method"]}}"#,
            "continue_on_error": boolean!("Keep going after a failing command. Default false."),
        }, required: ["commands"]),
        mutates: true,
    },
    // --- Code navigation -----------------------------------------------------------
    MethodSpec {
        name: "editor.find_symbol",
        help: "Search the project's / game's source code index for symbols by name: structs, enums, traits, fns \
               (methods as Type::fn), plugins (impl Plugin), add_systems / add_plugins registrations, Rhai and WGSL \
               fns. Ranking: exact > prefix > substring > fuzzy. Returns [{name, kind, file, rel, line, doc, detail, \
               module, derives?, container?}]. Follow up with editor.read_source.",
        params_schema: schema!({
            "query": string!("Name or part of it, e.g. 'Player', 'move_', 'Player::new'. An empty string together with kind lists every symbol of that kind."),
            "kind": enumeration!("Only this kind. component / resource = types deriving Component / Resource; system = add_systems registrations.", ["struct", "enum", "trait", "type", "fn", "impl", "const", "static", "mod", "macro", "plugin", "system", "plugin_registration", "component", "resource", "any_type"]),
            "limit": integer!("Maximum results (default 20, max 500)."),
        }, required: ["query"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.find_references",
        help: "Every place a name is used in the indexed source (Rust, Rhai, WGSL): whole-word matches outside \
               comments and string literals, like the Code tab's Find References (right-click a name or Shift+F12). \
               By name only, without type checking, so other items with the same name are listed too; declarations \
               the index knows are marked. Returns {name, count, files, truncated, references: [{file, rel, line, \
               column, text, declaration}]} in file order. Follow up with editor.read_source.",
        params_schema: schema!({
            "name": string!("The name, e.g. 'Health', 'spawn_player' or 'celebrate'; for a path ('Player::new') the last segment is used."),
            "limit": integer!("Maximum references (default 200, max 5000)."),
            "show": boolean!("Also list them in the editor's Code tab (the side panel), for the user to see. Default false."),
        }, required: ["name"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.search",
        help: "Search everything at once, like the editor's Ctrl+K: scene objects (by name), asset files (by file \
               name, or path when the query has '/') and code symbols (structs, fns, plugins, Rhai / WGSL fns), best \
               match first (exact > prefix > word prefix > substring > fuzzy). Returns {results: [{kind, title, \
               detail, entity | path | file+line}], count, code_index_ready}. Prefix the query with o: a: c: for one \
               kind, or pass kinds.",
        params_schema: schema!({
            "query": string!("What to look for, e.g. 'ball', 'gold', 'player', 'a: textures/', 'c: spawn'."),
            "kinds": r#"{"type":"array","items":{"type":"string","enum":["object","asset","code"]},"description":"Only these kinds (default all)."}"#,
            "limit": integer!("At most this many results (default 30, max 200)."),
        }, required: ["query"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.script_breakpoints",
        help: "Rhai script breakpoints. With path + line: toggle it (or set: true / false); with condition and / \
               or log it is set with those (a condition stops only when the Rhai expression is true, e.g. \
               'this.speed > 2.0'; a log message makes a logpoint that logs to the console instead of stopping, \
               {expr} parts filled in, e.g. 'speed = {this.speed}'; an empty string clears one). path + clear: true removes \
               the script's breakpoints; no params lists them. While playing, the first breakpoint hit records \
               the rest of that call (each statement's line, locals, this. variables, call stack) and pauses the \
               game at the end of the frame; read and step it with editor.script_debug. Returns the debugger \
               state (as editor.script_debug).",
        params_schema: schema!({
            "path": string!("Script path relative to assets/ (as in the Script component), e.g. 'scripts/spinner.rhai'."),
            "line": integer!("1-based line."),
            "set": boolean!("true sets, false clears (default: toggle)."),
            "condition": string!("Stop only when this Rhai expression is true (sees locals and this). An empty string removes it."),
            "log": string!("Log this message instead of stopping ({expr} parts are evaluated). An empty string removes it."),
            "clear": boolean!("true removes every breakpoint in the script."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.script_debug",
        help: "Where a script breakpoint stopped: {stopped, script, entity, call, step, steps, line, function, locals, \
               this, stack, returned, truncated, breakpoints}. action moves through the recorded steps: 'over' (next \
               statement in this function), 'into' (next statement, into calls), 'out' (after this function \
               returns), 'back', or 'continue' (play on until a breakpoint is hit again; the result is in a later \
               call). The game stays paused while stopped.",
        params_schema: schema!({
            "action": string!("into | over | out | back | continue"),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.code_errors",
        help: "Shaders, Rhai scripts and the project's Rust code that have an error, read from the log: the file, kind \
               (shader / script / rust), line, column and error, plus the full message (with the source excerpt \
               for shaders, rustc's rendered message for Rust). Rust errors come from the last compile of the \
               game code (editor.game_code state 'failed'). \
               Bevy compiles a shader when something using it is drawn (an object in view, or its preview in the \
               Inspector); script errors come while playing (compile errors included). An error stays until its file is \
               saved again (the next compile / run reports it again if it is still wrong); script errors also go when \
               Play starts. `warnings` lists scripts that compile but do something other than written (a `\\n` in a \
               backtick string stays two characters; code outside a fn never runs), checked now on every script, no \
               Play needed. Returns {count, errors: [{path, kind, line, column, message, details}], warnings: [{path, \
               kind, line, column, message}]}.",
        params_schema: schema!(),
        mutates: false,
    },
    MethodSpec {
        name: "editor.script_api",
        help: "What Rhai scripts can call, read from the script engine itself: functions (vec3, find, spawn, send, \
               time…), methods and properties of entities (`this.rotate_y(..)`, `this.position`) and vectors, each \
               with its signatures and a one-line doc of what it does, plus the callbacks a script can define, and \
               Rhai's own math / string / array / map functions (sin, floor, parse_int, s.split, a.filter…; doc \
               starts with 'Rhai:'). Use it before writing a script. Returns {entries: [{name, kind, on, signatures, \
               doc}], count, callbacks}.",
        params_schema: schema!({
            "filter": string!("Only names containing this (case-insensitive), e.g. 'rotate'."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.import_project",
        help: "Attached mode: turn the running game's live world into a new editor project (import a Bevy game \
               made outside the editor). Names, transforms, hierarchy, lights, cameras, clear colour and ambient \
               light become editor components; meshes built in code are written as GLB (MeshAsset), loaded glTF \
               scenes are copied (GltfModel), StandardMaterials become MaterialSpecs; the game's own components \
               are kept as data (ImportedData) and IMPORT.md lists which game functions use each one. The game's \
               source folders go into project.ron so its code stays searchable. Returns counts, the game \
               components with their users, what was not carried over, warnings and how to open the project.",
        params_schema: schema!({
            "dir": string!("Folder for the new project (created if missing)."),
            "scene": string!("Scene file name without extension (default 'imported')."),
            "overwrite": boolean!("Replace that scene file if it exists (default false)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.code_map",
        help: "The game's architecture from its source: every plugin (impl Plugin, or a fn that calls add_systems / \
               add_plugins), the systems it registers with their schedule (Update, FixedUpdate, OnEnter(..), observer), \
               what each system's signature writes / reads / filters by, whether it takes Commands or the World, \
               whether it runs now, and the plugins each one adds. Start here to understand an unfamiliar Bevy game, \
               then follow defined_at with editor.read_source. Rhai scripts are listed too: their fns, the components \
               they read / write, params, the messages they send and the scene objects that use them. Returns \
               {groups: [{name, kind, at, doc, plugins_added, systems: [{name, module, schedule, writes, reads, filters, \
               commands, exclusive, running, defined_at, registered_at}]}], scripts: [{rel, file, fns, writes, reads, \
               params, does: [{what, line}], sends: [{to, message, line}], used_by}], group_count, system_count, build_ms}.",
        params_schema: schema!({
            "filter": string!("Only plugins / systems whose name, schedule or data types contain this text, e.g. 'Player' or 'FixedUpdate'."),
            "limit": integer!("Maximum groups (default 100)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.type_uses",
        help: "Which functions in the indexed source use a component, resource or message type, and how: writes (&mut T, \
               Mut<T>, ResMut<T>, MessageWriter<T>), reads (&T, Res<T>, MessageReader<T>), filters by (With, Without, \
               Changed, Added, Has) or creates / removes it in the body. Rhai scripts count through get / set / add / \
               remove(\"T\"). Static analysis of the signatures, so it also finds code that is not running. Returns \
               {type, count, uses: [{function, access, file, rel, line, snippet}]}, strongest use first. Follow up with \
               editor.read_source.",
        params_schema: schema!({
            "type": string!("Type name or path, e.g. 'Player', 'Health' or 'bevy_transform::components::transform::Transform'."),
            "limit": integer!("Maximum rows (default 50, max 1000)."),
        }, required: ["type"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.type_source",
        help: "Where a type is defined: a component / resource type path, or the short name of a registered type \
               (e.g. 'Vignette', 'GameCamera'). The indexed code first (the project, a game's crates), else the \
               crate's own folder: Bevy's and other dependencies' source in Cargo's registry, or the editor's \
               workspace. Returns {type, path, line, origin: indexed|crate}; read it with editor.read_source.",
        params_schema: schema!({ "type": string!("Type path or short name.") }, required: ["type"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.read_source",
        help: "Read a source file from the indexed folders (or a crate source file editor.type_source named) with line numbers ('>' marks the requested line). path can \
               be absolute, relative to the project / workspace, a unique file name like 'player.rs', or 'file.rs:42'. \
               Returns {path, start_line, end_line, total_lines, text}.",
        params_schema: schema!({
            "path": string!("File path (absolute, relative to the assets folder like editor.code_errors gives it, relative to an indexed folder, a unique suffix, or path:line). Assets-relative paths also find files written since the index last looked."),
            "line": integer!("1-based line to center on. Without it the file is read from the top."),
            "context": integer!("Lines before and after the line (default 20, max 400); without line, 2 x context lines from the top."),
            "show": boolean!("Also open the file at that line in the editor's Code tab. Default false."),
        }, required: ["path"]),
        mutates: false,
    },
    // --- Level design: the Scatter brush -------------------------------------
    MethodSpec {
        name: "editor.scatter",
        help: "Scatter objects onto surfaces like the Scatter brush (Window > Scatter Brush; Unity's Prefab Brush): one \
               stroke at center or one dab at each of points. Each dab picks random points in the disc of radius around it \
               (min_spacing apart, jitter 0 = regular layout, 1 = random) and ray casts them straight down onto the meshes \
               below (terrain, floors, objects; not objects scattered before unless on_scattered), starting ray_height above \
               the point. Each object is a weighted random palette entry (a prefab or scene file, a model, or a primitive) \
               with a random uniform scale in scale, a random Y rotation, a random tilt, optionally aligned to the surface \
               normal and offset along it; surfaces steeper than slope_limit and points too close to objects of the same \
               group are skipped. Objects go under a group object ('Scatter: <first entry>' by default, made when needed), \
               are ordinary scene objects saved with the scene, and carry a ScatterInstance marker so editor.scatter_erase \
               and the brush's eraser only remove scattered objects. One undo step. The same seed on the same scene gives the \
               same result. Returns {count, objects: [{id, name, position, rotation, scale, surface}], group, rejected: \
               {no_surface, too_steep, too_close}, seed, dry_run}.",
        params_schema: schema!({
            "palette": r#"{"type":"array","items":{"type":["object","string"]},"description":"What to place: [{path: a prefab / scene file (.scn.ron) or a model (.glb, .gltf, .fbx) relative to assets/, or primitive: cube, sphere, cylinder, capsule, cone, torus; weight (default 1): how often it is picked}]. Primitives stand on the surface."}"#,
            "center": vec3!("Where the stroke is: the disc is around this point, rays start ray_height above it and go down."),
            "points": r#"{"type":"array","items":{"type":"array","items":{"type":"number"}},"description":"Instead of center: a list of [x, y, z], one dab at each (a stroke along a path)."}"#,
            "radius": number!("Disc radius in meters (default 3)."),
            "count": integer!("Points tried per dab. Without it, density decides."),
            "density": number!("Objects per square meter (default 0.5): each dab fills its disc up to this, counting objects already there."),
            "min_spacing": number!("No two objects of the group closer than this, meters (default 0.75; 0 = no limit)."),
            "jitter": number!("0 = a regular hexagonal layout, 1 = random positions (default 1)."),
            "seed": integer!("Random seed (default 0); the same seed and scene give the same objects."),
            "scale": r#"{"type":["array","number"],"items":{"type":"number"},"description":"Uniform scale range [min, max] (default [0.8, 1.2]), or one number."}"#,
            "rotate_y": r#"{"type":["boolean","number"],"description":"Random rotation about the up axis: true = any angle (default), false = none, a number = the range width in degrees centered on 0."}"#,
            "tilt": number!("Tip each object over by up to this many degrees in a random direction (default 0)."),
            "align_to_normal": r#"{"type":["boolean","number"],"description":"0 or false = upright (default), 1 or true = standing on the surface normal, in between = part way."}"#,
            "offset": number!("Move each object this far along the surface normal (negative sinks it in). Default 0."),
            "slope_limit": number!("No objects on surfaces steeper than this many degrees (default 60; 90 allows walls)."),
            "surface": r#"{"type":["string","object"],"description":"What to paint on: any (default, every mesh), selected (the selected objects), {layers: [names]} (objects whose Collider3d is on these collision layers) or {objects: [entities]}."}"#,
            "on_scattered": boolean!("Also land on objects scattered earlier (moss on rocks). Default false: rays go through them."),
            "group": string!("The group object (a root object) to put them under: auto (default: Scatter: <first palette entry>), none (scene root) or a name (found or made)."),
            "parent": entity!("Put them under this existing object instead of a group."),
            "ray_height": number!("How far above each point the downward ray starts (default radius + 1)."),
            "dry_run": boolean!("Only report what would be placed (positions, scales); nothing is spawned."),
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.scatter_erase",
        help: "Delete scattered objects (made by editor.scatter or the Scatter brush; they carry a ScatterInstance marker) \
               whose position is within radius of center. Hand-placed objects are never touched. group limits it to the \
               children of one group object. One undo step. Returns {erased, objects: [{id, name}]}.",
        params_schema: schema!({
            "center": vec3!("Middle of the sphere to clear."),
            "radius": number!("Sphere radius in meters."),
            "group": entity!("Only objects under this group object (e.g. Scatter: Rock)."),
        }, required: ["center", "radius"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.scatter_settings",
        help: "Read or change the Scatter Brush window's settings (what the brush paints in the Scene view): the same keys as \
               editor.scatter (palette, radius, density, min_spacing, jitter, scale, rotate_y, tilt, align_to_normal, offset, \
               slope_limit, surface, on_scattered, group, parent, seed) plus projection (normal: along the surface normal, \
               down, view) and erase (palette: Shift / Ctrl strokes act on the palette's objects, any: on every scattered \
               object). paint true turns the Scene-view brush on (as the window's Paint button), false off. Returns \
               {settings, painting, last_stroke}.",
        params_schema: schema!({
            "set": any!("An object of settings to change, e.g. {radius: 2, palette: [{primitive: sphere}]}; keys not given stay."),
            "paint": boolean!("Turn the Scene-view Scatter brush on (true) or off (false)."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.spline_create",
        help: "Make an object with a Spline (Unity's GameObject > Spline). points: knots as [x, y, z] (or {position, tangent_in?, tangent_out?, mode?, rotation?}), world space unless space='local'; without points it gets the default three-knot curve. Without position the object goes to the first point. mode sets every knot's tangent mode (auto = smooth, linear = corners, mirrored / continuous / broken = Bezier). closed joins the last knot to the first; draw=true turns on the Scene view's Spline tool. Add SplineExtrude (tube or road mesh), SplineInstantiate (copies along it) or SplineAnimate (on another object, to move along it) with editor.add_component. Returns {id, name, knots: [{index, position, tangent_in, tangent_out, mode}], count, closed, length}.",
        params_schema: schema!({
            "points": any!("Knots: a list of [x, y, z] or {position, tangent_in?, tangent_out?, mode?, rotation?}. Default: a three-knot curve."),
            "closed": boolean!("Join the last knot to the first. Default false."),
            "mode": enumeration!("Tangent mode of knots that give none.", ["auto", "linear", "mirrored", "continuous", "broken"]),
            "space": enumeration!("Space of points and tangents: world (default) or local (the object's own).", ["world", "local"]),
            "name": string!("Object name (default Spline)."),
            "position": vec3!("The object's position (default: the first point, or in front of the Scene camera)."),
            "rotation": vec3!("The object's Euler degrees [pitch, yaw, roll]."),
            "scale": vec3!("The object's scale."),
            "parent": entity!("Parent object (default: scene root)."),
            "select": boolean!("Select the new object (default true)."),
            "draw": boolean!("Turn on the Scene view's Spline tool for it (default false)."),
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.spline_set",
        help: "Replace a Spline's knots (the object gets a Spline if it has none). knots: [x, y, z] or {position, tangent_in?, tangent_out?, mode?, rotation? (Euler degrees, the knot's roll)}; tangents are relative to the knot. Without a mode a knot is auto (no tangents), mirrored (one tangent) or broken (both). World space unless space='local' (the object's own). closed keeps its value when left out. Returns {knots, count, closed, length}.",
        params_schema: schema!({
            "entity": entity!("The spline object."),
            "knots": any!("A list of [x, y, z] or {position, tangent_in?, tangent_out?, mode?, rotation?}."),
            "closed": boolean!("Join the last knot to the first (default: unchanged)."),
            "mode": enumeration!("Tangent mode of knots that give none.", ["auto", "linear", "mirrored", "continuous", "broken"]),
            "space": enumeration!("world (default) or local.", ["world", "local"]),
        }, required: ["entity", "knots"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.spline_add_knot",
        help: "Add a knot to a Spline: at the end, or before index (0 = the start). position in world space unless space='local'; tangent_in / tangent_out / mode / rotation as in editor.spline_set (default an auto knot). Returns {index, knots, count, closed, length}.",
        params_schema: schema!({
            "entity": entity!("The spline object."),
            "position": vec3!("The knot's position."),
            "index": integer!("Insert before this knot (default: after the last)."),
            "tangent_in": vec3!("In tangent, relative to the knot."),
            "tangent_out": vec3!("Out tangent, relative to the knot."),
            "mode": enumeration!("Tangent mode (default auto).", ["auto", "linear", "mirrored", "continuous", "broken"]),
            "rotation": vec3!("The knot's rotation, Euler degrees (its roll)."),
            "space": enumeration!("world (default) or local.", ["world", "local"]),
        }, required: ["entity", "position"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.spline_sample",
        help: "Points along a Spline: count evenly spaced by length (default 16, both ends included), or t (a number or a list, 0..1 = the fraction of the length, like Unity's normalized t). Each point has position, unit tangent (the direction of travel) and up, in world space unless space='local'. Also returns the knots, count, closed and length.",
        params_schema: schema!({
            "entity": entity!("The spline object."),
            "count": integer!("Evenly spaced points (default 16, max 10000)."),
            "t": any!("A fraction of the length 0..1, or a list of them (instead of count)."),
            "space": enumeration!("world (default) or local.", ["world", "local"]),
        }, required: ["entity"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.mesh_boolean",
        help: "ProBuilder's Boolean tool (GameObject > ProBuilder > Boolean, or its Mesh Boolean window): Union, Subtract or \
               Intersect two objects' meshes into a new object with an editable mesh (ProMesh) at a's place, named \
               'Boolean (Union)' etc. and selected; one undo step. a and b are objects with a ProMesh, a primitive or any mesh \
               (a model's part; an object without a mesh of its own uses its children's). Both must be closed, watertight \
               meshes (a Plane is not). Faces keep their material (b's material file is added to the result's slots), \
               smoothing group and UVs; cut faces merge back into whole polygons. keep_originals (default true) hides a and b, \
               false deletes them. Returns {entity, op, faces, vertices, materials, a_faces, b_faces, originals: hidden|deleted}.",
        params_schema: schema!({
            "a": entity!("The first object (Subtract: the one that is cut; the result goes at its place)."),
            "b": entity!("The second object (Subtract: the cutter)."),
            "op": enumeration!("The operation.", ["union", "subtract", "intersect"]),
            "keep_originals": boolean!("Keep a and b, hidden (default true); false deletes them."),
            "name": string!("Name of the new object (default 'Boolean (Union)' etc.)."),
        }, required: ["a", "b", "op"]),
        mutates: true,
    },
    // --- Animation Rigging (IK) ---------------------------------------------------
    MethodSpec {
        name: "editor.ik_add",
        help: "Add an IK constraint (Animation Rigging) to a model object, set up from its bones: kind two_bone (a limb: tip = the hand or foot; mid and root default to its parent and grandparent), chain (tip and root, or length bones up from the tip; FABRIK or CCD; optional cone_limit or hinge joint limits), look_at (bones root first, or tip = the head and length bones up; default a bone named like Head) or foot_placement (feet, default the bones named like foot, paw or hoof; the pelvis is their common parent). Bones are paths inside the model ('Armature/Hips/Spine') or unique bone names. With name the constraint goes on a new object under the model (for several of one kind). create_target makes an 'IK Target' object at the tip and targets it. The model must have spawned: right after spawning it answers 'still loading', call again. Returns the constraint as editor.ik_info lists it.",
        params_schema: schema!({
            "entity": entity!("The model object (or an object under it)."),
            "kind": enumeration!("The constraint.", ["two_bone", "chain", "look_at", "foot_placement"]),
            "tip": string!("two_bone and chain: the end bone (hand, foot, tail tip); look_at: the head. A path inside the model or a unique bone name."),
            "mid": string!("two_bone: the middle bone (elbow, knee); default the tip's parent."),
            "root": string!("two_bone: the root bone (default the mid's parent); chain: the first bone that turns (default length bones above the tip)."),
            "length": integer!("chain: how many bones above the tip the root is (default 3); look_at: bones in the chain that ends at the head (default 3)."),
            "bones": r#"{"type":"array","items":{"type":"string"},"description":"look_at: the bones that turn, root first, e.g. ['Spine2', 'Neck', 'Head']; their shares are 0.3, 0.5 and so on, 1 for the last."}"#,
            "feet": r#"{"type":"array","items":{"type":"string"},"description":"foot_placement: the foot (or paw) bone of each leg; the knee and thigh are its parent and grandparent."}"#,
            "pelvis": string!("foot_placement: the bone every leg hangs from (default their nearest common parent)."),
            "target": entity!("The object the tip reaches for or the head looks at (stored by its name)."),
            "hint": entity!("two_bone: an object the middle joint bends towards."),
            "create_target": boolean!("Create an 'IK Target' object at the tip and use it as the target. Default false."),
            "name": string!("Put the constraint on a new object with this name under the model (for a second constraint of one kind, e.g. 'LeftHandIK')."),
            "weight": number!("0 = off (the animation untouched), 1 = full. Default 1."),
            "solver": enumeration!("chain: the solver (default fabrik).", ["fabrik", "ccd"]),
            "iterations": integer!("chain: most passes per frame (default 10)."),
            "tolerance": number!("chain: close enough, in world units (default 0.001)."),
            "cone_limit": number!("chain: every joint stays within this many degrees of its animated direction."),
            "hinge": any!("chain: every joint turns only about an axis of its own bone space, e.g. {axis: [1, 0, 0], min: -90, max: 90} in degrees."),
            "aim_axis": vec3!("look_at: the head's axis that points at the target, in its own space (default [0, 0, 1])."),
            "keep_upright": boolean!("look_at: keep the head from rolling (default true)."),
            "maintain_target_rotation": boolean!("two_bone: the tip also takes the target's rotation."),
            "max_step_up": number!("foot_placement: how far above the character's ground a foot may step (default 0.5)."),
            "max_step_down": number!("foot_placement: how far below it a foot reaches and the pelvis lowers (default 0.5)."),
            "foot_height_offset": number!("foot_placement: raise planted feet by this much (default 0)."),
            "layers": r#"{"type":"array","items":{"type":"string"},"description":"foot_placement: the collision layers feet stand on (default every layer but Ignore Raycast)."}"#,
        }, required: ["entity", "kind"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.ik_info",
        help: "The IK constraints (Animation Rigging) on an object and the objects below it, and those working on it as their model: {entity, constraints: [{entity, name, kind (TwoBoneIK, ChainIK, LookAt or FootPlacement), weight, model, problem (null when set up), bones [{path, position}] root to tip, target {name, entity, position}, hint, tip_position, reach_error (tip to target now, world units), solver_error, aim_error_degrees (LookAt), legs [{foot, knee, thigh, planted, ground, normal, offset, target, foot_position}] and pelvis {path, offset} (FootPlacement)}]}. Positions are world space, after the IK ran this frame.",
        params_schema: schema!({
            "entity": entity!("A model object, a constraint object, or an object above them."),
        }, required: ["entity"]),
        mutates: false,
    },
    // --- Hitboxes and ragdolls (Unity's Ragdoll Wizard) --------------------------
    MethodSpec {
        name: "editor.create_hitboxes",
        help: "Hitboxes on a model's bones (Unity's Ragdoll Wizard bone mapping; Edit mode, one undo step): an object under each main bone with a Hitbox (name head, torso or limb that hits report, damage multiplier 2, 1 or 0.75) and a Collider3d (capsule, or box for a humanoid's pelvis and chest) sized from the bone lengths and the mesh bounds, on layer (default Hitbox, added to Project Settings > Physics when missing). Without bones: a humanoid's 11 wizard bones from its avatar (pelvis, chest, head, upper and lower arms and legs), else the bones named like a head, spine, hips, arms and legs. bones lists bone names or paths (or {bone, name, multiplier} objects); each runs to the next listed bone below it, else its child in line. In Play hitboxes follow the animated pose (after the IK), are their own kinematic bodies and never block or push character controllers; raycasts report them (hitbox {name, damage_multiplier, bone, bone_path, character}). Replaces the model's hitboxes. The model must have spawned: right after spawning it answers 'still loading', call again. Returns {model, humanoid, replaced, layer, layer_added, count, hitboxes: [{entity, bone, name, damage_multiplier, position}]}.",
        params_schema: schema!({
            "entity": entity!("The model object (or the character object above it)."),
            "bones": r#"{"type":"array","items":{"type":["string","object"]},"description":"The bones to put hitboxes on: names or paths ('b_Head_05', 'Armature/Hips/Spine'), or {bone, name, multiplier} objects to set what hits report. Default: the humanoid avatar's bones, else the bones named like a head, spine, hips, arms and legs."}"#,
            "layer": string!("The collision layer of the hitboxes (default 'Hitbox', added to the project when missing)."),
        }, required: ["entity"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.create_ragdoll",
        help: "A ragdoll from a model's hitboxes (Unity's Ragdoll Wizard; Edit mode, one undo step): a Ragdoll component on the model listing each hitbox as a part with its parent part (the nearest hitbox above it), its mass (total_mass, default 70 kg, split by the parts' volumes) and its joint (ball with swing and twist limits for shoulders, hips, neck and spine; hinge for elbows and knees; none for the root). In Play it is off (the parts follow the animation) until a script calls this.ragdoll(true) or editor.ragdoll {on: true}. Needs editor.create_hitboxes first. Returns {model, total_mass, parts: [{bone, parent, mass, joint {kind, swing, twist or max_bend}}]}.",
        params_schema: schema!({
            "entity": entity!("The model object (or the character object above it)."),
            "total_mass": number!("The mass the parts share, in kg (default 70)."),
        }, required: ["entity"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.ragdoll",
        help: "A model's ragdoll: its parts and state (Animated or Ragdoll while playing, null while editing). While playing, on true turns it on (the parts become dynamic bodies tied by joints, the animation lets go of their bones; impulse hits the part nearest point) and on false off (the animation takes the bones back); the state changes on the next frame. Returns {model, total_mass, parts, state, playing, requested: on, off or null}.",
        params_schema: schema!({
            "entity": entity!("The model object with the Ragdoll (or the character object above it)."),
            "on": boolean!("Play mode: turn the ragdoll on (true) or off (false). Leave out to only read the state."),
            "impulse": vec3!("With on true: an impulse (N s, world space) on the part nearest point (the root part without one)."),
            "point": vec3!("With on true: where the impulse hits (world space)."),
        }, required: ["entity"]),
        mutates: false,
    },
    // --- Shader Graph (Unity's) ------------------------------------------------
    MethodSpec {
        name: "editor.shadergraph_create",
        help: "Create a Shader Graph file (*.shadergraph.ron, Unity's Shader Graph: a node graph that becomes a WGSL shader). template lit (default: a Base Color property wired into Base Color, PBR lighting) or unlit. Use it on an object like a .wgsl file: ShaderMaterial.shader = the path (editor.add_component / set_component), or drop it on the object. Returns the graph as editor.shadergraph_info does. Errors if the file exists.",
        params_schema: schema!({
            "path": string!("File relative to assets/, e.g. 'shaders/glow.shadergraph.ron' (the extension is added when missing)."),
            "template": enumeration!("lit (default) or unlit.", ["lit", "unlit"]),
            "open": boolean!("Also show it in the Shader Graph window. Default false."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.shadergraph_info",
        help: "A Shader Graph: {path, unsaved, settings {surface opaque|transparent, lighting lit|unlit, two_sided, alpha_clip}, properties [{name, reference, type, min, max, default, texture, slot (where it lives on the ShaderMaterial: color, secondary_color, params.x.., extra_params.., property_block[0..15].x.. for what doesn't fit those, texture, texture_2, texture_3, texture_4)}], nodes [{id, kind, name, category, position, options, inputs [{id, label, type, resolved, from {node, port} or value, default}], outputs [{id, label, type, resolved}]}], edges [{from, from_port, to, to_port}], output_connections {port: {node, port}}, has_vertex_stage, error {message, node, line} (graph or WGSL check problem), compile_error {message, line, node} (Bevy's, from the log), wgsl (the generated shader), prepass_wgsl (with wgsl: the Alpha Clipping shader of the depth prepass and shadows), undo, redo, window (when the Shader Graph window shows it: canvas, zoom, nodes [{id, rect, header, preview (the node preview's rect when shown)}], ports [{node, port, output, center}], wires [{from, from_port, to, to_port, point}], blackboard rows, previews [{node, sphere, animated, error}], in pixels of an editor.screenshot region=window image, for ui_click / ui_drag)}. The Output node has id 'output'.",
        params_schema: schema!({
            "path": string!("Graph file relative to assets/, e.g. 'shaders/hologram.shadergraph.ron'."),
            "wgsl": boolean!("Include the generated WGSL. Default true."),
            "open": boolean!("Also show it in the Shader Graph window (its rects come from the next frame). Default false."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.shadergraph_edit",
        help: "Edit a Shader Graph with a list of ops, applied in order as one undo step of the graph (all or none), then saved (objects using it update; save: false keeps the edit unsaved in the editor). Ops: {op: add_node, kind, id?, position? [x, y], values? {port: value}, options? {space|mask|property: ...}, property?}; {op: remove_node, id or ids}; {op: connect, from, from_port (default Out), to, to_port}; {op: disconnect, to, to_port} (or from, from_port: every wire from that output); {op: set_value, node, port, value} (a number fills every component, [x, y, z, w], or a color '#rrggbb' / CSS name for color ports); {op: set_option, node, option, value}; {op: move_node, id, position}; {op: duplicate, ids, offset?}; {op: copy, ids} (changes nothing: its created entry and the result's clipboard are the clipboard text, RON, what Ctrl+C in the window copies: the nodes, the wires between them and the properties their Property nodes read); {op: paste, text, at? [x, y]} (Ctrl+V: new ids, inner wires kept, the top-left node at at, properties the graph lacks added; created_all lists every new node); {op: add_property, name, type (Float, Range, Color, Vector2, Vector3, Vector4, Texture2D, Boolean), reference?, default?, min?, max?, texture?}; {op: set_property, reference (or name), new_name?, new_reference?, type?, default?, min?, max?, texture?}; {op: remove_property, reference}; {op: set_settings, surface? opaque|transparent, lighting? lit|unlit, two_sided?, alpha_clip?}. A node id written '$2' means the node op 2 of this call created. The Output node is 'output' with ports PositionOffset (vertex, object space), BaseColor, Alpha, AlphaClipThreshold, Emission, Metallic, Smoothness, NormalTS, Occlusion; port names match loosely ('base color'). Types convert like Unity (a Float fills every component, longer vectors are cut, shorter get zeros). A graph has up to 4 Texture2D properties and 2 colors + 8 numbers + 16 vec4s of others. Alpha Clipping cuts the shadows and the depth prepass too. Properties are set per object on its ShaderMaterial (the Inspector shows them by name; editor.shadergraph_properties sets them by name). Returns the graph as editor.shadergraph_info (without wgsl unless wgsl: true) plus created (each op's new id, reference or copied text), created_all, clipboard (the last copy's text) and saved; an error names the op.",
        params_schema: schema!({
            "path": string!("Graph file relative to assets/, e.g. 'shaders/hologram.shadergraph.ron'."),
            "ops": r#"{"type":"array","items":{"type":"object"},"description":"The edits, e.g. [{op: add_node, kind: FresnelEffect, values: {Power: 3}}, {op: connect, from: '$0', to: output, to_port: Emission}]."}"#,
            "save": boolean!("Write the file after the edits. Default true."),
            "wgsl": boolean!("Include the generated WGSL in the result. Default false."),
            "to_clipboard": boolean!("Also put a copy op's text on the system clipboard (for Ctrl+V in a Shader Graph window). Default false."),
        }, required: ["path", "ops"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.shadergraph_nodes",
        help: "The Shader Graph node library: {nodes: [{kind, name, category, description, inputs [{id, label, type (Float, Vector2, Vector3, Vector4, Dynamic, DynamicVector, Texture2D), default (a value, or the mesh's uv / normal / view_dir when unwired), color}], outputs [{id, label, type}], options [{id, label, choices, default}]}], property_types, types, output_node}. Categories: Input (Time, UV, Position, Normal Vector, View Direction, Vertex Color, Screen Position, Property), Constant, Math, Channel, UV, Procedural, Texture, Artistic.",
        params_schema: schema!({
            "category": string!("Only this category, e.g. 'Math' or 'Procedural'."),
            "kind": string!("Only this node kind, e.g. 'FresnelEffect' or 'fresnel effect'."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.shadergraph_properties",
        help: "The Shader Graph property values of an object (its ShaderMaterial's shader is a .shadergraph.ron), by reference: {entity, shader, properties: {reference: {name, type, slot, value (a number, [x, y, ..], a color as sRGB [r, g, b, a], or a texture's path)}}, set}. With values, sets them first (by reference or display name; one undo step; all or none): {'_RimColor': '#00ffff', 'Speed': 2, 'Detail Map': 'textures/detail.png'}. editor.set_component on a ShaderMaterial takes the same map as value.properties.",
        params_schema: schema!({
            "entity": string!("The object (id or name)."),
            "values": r#"{"type":"object","description":"Property values to set, by reference or name: a number (fills a vector), [x, y, z, w], true or false, a color '#rrggbb' / CSS name / [r, g, b, a] (sRGB), or a texture path ('' clears it)."}"#,
        }, required: ["entity"]),
        mutates: true,
    },
    MethodSpec {
        name: "editor.shadergraph_preview",
        help: "Node previews of the Shader Graph window (Unity's preview under a node): the graph with that node's output as the color, unlit, on a quad (a sphere when the node reads position, normal or view direction). They render only when the graph changes and while the window shows them (nodes reading Time animate while it is open), off-screen nodes don't render. on: true shows a node's preview, false hides it; omitted: just the state. The window must show the graph (editor.shadergraph_info open: true). Returns {path, previews [{node, sphere, animated, error}]}; previews also show in editor.shadergraph_info's window.",
        params_schema: schema!({
            "path": string!("The graph shown in the Shader Graph window, relative to assets/."),
            "node": string!("The node id, e.g. 'n3'."),
            "on": boolean!("Show (true) or hide (false) the node's preview."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.mixer_create",
        help: "Create an Audio Mixer file (*.mixer.ron, Unity's AudioMixer; Window > Audio > Audio Mixer edits it). template starter (default: Master with Music, SFX, UI and Voice under it, one snapshot named Snapshot, each group's volume exposed to scripts as <Group>Volume) or empty (Master and one snapshot). A sound plays through a group when its AudioSource3d.output is '<file>#<group>', e.g. 'audio/main.mixer.ron#SFX' (editor.set_component). Returns the mixer as editor.mixer_info does. Errors if the file exists.",
        params_schema: schema!({
            "path": string!("File relative to assets/, e.g. 'audio/main.mixer.ron' (the extension is added when missing)."),
            "template": enumeration!("starter (default) or empty.", ["starter", "empty"]),
            "open": boolean!("Also show it in the Audio Mixer window. Default false."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.mixer_info",
        help: "An Audio Mixer: {path, unsaved, groups [{name, parent, depth, mute, solo, bypass, volumes {snapshot: dB}, exposed_as, output (the value for AudioSource3d.output)}], snapshots, start_snapshot, exposed [{name, group}], problems, playing, live (while playing: {snapshot (the one it is at or moving to), blend (0..1 while a transition runs, else null), overrides {parameter: dB set by scripts}, volumes {group: dB now}, gains {group: factor now, parents, mute and solo included}}), routed [{entity, group}] (scene objects whose AudioSource3d plays through it), window (when the Audio Mixer window shows it: snapshot (the one its faders edit, null = the start one), strips [{group, fader (rect), fader_top, fader_bottom, mute, solo, bypass}], snapshots and groups [{name, center}], in pixels of an editor.screenshot region=window image, for ui_click / ui_drag)}. Without path: {mixers: [{path, groups, error}]}, every mixer in the project. Volumes are dB from -80 (silent) to 20; a sound plays at its own volume times its group's gain.",
        params_schema: schema!({
            "path": string!("Mixer file relative to assets/, e.g. 'audio/main.mixer.ron'. Omit to list the project's mixers."),
            "open": boolean!("Also show it in the Audio Mixer window (its rects come from the next frame). Default false."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.mixer_edit",
        help: "Edit an Audio Mixer with a list of ops, applied in order as one undo step (all or none), then saved (save: false keeps a draft); the running game hears every change at once (Unity's Edit in Play Mode). File ops: {op: add_group, name, parent? (default Master)}; {op: remove_group, name} (and the groups under it); {op: rename_group, name, new_name}; {op: move_group, name, parent}; {op: set_volume, group, db (-80..20), snapshot? (default the start snapshot)}; {op: set_group, name, mute?, solo?, bypass?} (bypass skips the group's fader: this mixer has no effects); {op: add_snapshot, name, copy_from? (default the start snapshot)}; {op: remove_snapshot, name}; {op: rename_snapshot, name, new_name}; {op: set_start_snapshot, name}; {op: expose, name, group} (scripts then call mixer_set(name, dB)); {op: unexpose, name}; {op: rename_exposed, name, new_name}. Live ops, only while playing, act on the running game as a script would: {op: transition_to, snapshot, seconds? (default 0)}; {op: set_param, name, db}; {op: clear_param, name}. Returns the mixer as editor.mixer_info plus saved; an error names the op.",
        params_schema: schema!({
            "path": string!("Mixer file relative to assets/, e.g. 'audio/main.mixer.ron'."),
            "ops": r#"{"type":"array","items":{"type":"object"},"description":"The edits, e.g. [{op: add_group, name: Ambience, parent: SFX}, {op: set_volume, group: Ambience, db: -6}]."}"#,
            "save": boolean!("Write the file after the edits. Default true."),
        }, required: ["path", "ops"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.build_dependencies",
        help: "What a build would ship, without building (File > Build Settings, Strip Unused Assets, like Unity): starting from the Scenes In Build (or only scene), every file they use, followed through prefabs, variants, materials, Animator Controllers, masks, Shader Graphs, data assets, mixers, terrains, scripts' string paths, shader #imports and models' textures, plus side files (.meta, rig settings, material remaps; an FBX ships as its imported GLB) and everything in the always-included folders (resources/ by default). Returns {strip_unused_assets, included, included_bytes, excluded, excluded_bytes, missing_scenes, summary, scenes, files [{path, bytes, reason, referrer}], excluded_files [{path, bytes}]}. With strip_unused_assets off (editor.set_project_settings build) everything ships.",
        params_schema: schema!({
            "scene": string!("Only this scene (relative to assets/), e.g. 'scenes/main.scn.ron'. Default: every scene in the build."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.lighting",
        help: "The open scene's lighting (Unity's Lighting window, Window > Rendering > Lighting), and changes to it. Its settings are the scene's Environment component (made when missing): sky {kind None|Procedural|Cubemap|Panoramic|SixSided, procedural {sun_disk None|Simple|HighQuality, sun_size, sun_size_convergence, atmosphere_thickness, sky_tint, ground, exposure}, texture (Cubemap: a 6-layer .ktx2; Panoramic: a 2:1 .hdr / .png / .jpg, its middle toward +X), faces {front (-Z), back (+Z), left (+X), right (-X), up, down} (SixSided), tint, exposure, rotation (degrees)}, clear_color (the background without a sky), sun (a directional light's name; empty: the brightest), ambient_source Skybox|Gradient|Color with ambient_intensity (Skybox), ambient_gradient {sky, equator, ground} and ambient_brightness (cd/m2, Gradient and Color), ambient_color (Color), reflections {source Skybox|Custom, cubemap (Custom: a filtered cube .ktx2, e.g. a baked probe), resolution R16..R1024, intensity}. settings merges like editor.set_component (enum variants by name, colors '#rrggbb'). The sky lights the scene: its cube map is filtered on a worker thread into reflections (GGX mips) and ambient light (irradiance) for every game camera and the Scene view, again only when the settings change, the sun moves (procedural sky; a script turning the sun is a time of day) or a sky texture loads. Fog is per camera: the primary camera's CameraEffects (fog.camera names it). Returns {environment {entity, value}, sun, generation {status idle|waiting|generating, waiting_for (texture paths), generated (a count that grows with each finished generation: wait for it after a change), milliseconds, error, maps {skybox, environment_light, intensity}}, scene_view_skybox, probes [{entity, mode Baked|Realtime, refresh, size, resolution, baked, baked_diffuse, capturing, bake {state capturing|filtering|done|failed, file, diffuse_file, milliseconds, unsettled, error}}], baking (probes still baking), bake_folder, fog}.",
        params_schema: schema!({
            "settings": any!("Environment fields to change, e.g. {sky: {kind: 'Procedural', procedural: {atmosphere_thickness: 1.5}}, ambient_source: 'Skybox', reflections: {resolution: 'R256'}}."),
            "regenerate": boolean!("Make the sky's maps again now (they follow edits on their own)."),
            "scene_view_skybox": boolean!("The Scene view's Skybox toggle: draw the sky behind the Scene view."),
        }),
        mutates: true,
    },
    MethodSpec {
        name: "editor.lighting_bake",
        help: "Generate Lighting (Unity's Lighting window button): make the sky's lighting again and bake reflection probes: every Baked ReflectionProbe, or the listed ones. A bake renders the probe's six faces from its position (six 90 degree cameras into Rgba16Float images, read back once the view has settled), filters them (GGX roughness mips + irradiance) on a worker thread and writes two KTX2 files into assets/lighting/<scene>/ (probe_<n>.ktx2 and probe_<n>_diffuse.ktx2; a probe baked before keeps its number), which the probe's baked / baked_diffuse then name (one undo step) and a built game loads. It takes a few frames: poll editor.lighting (probes[].bake.state done / failed). Make a probe with editor.spawn {kind: 'reflection_probe'} (GameObject > Light > Reflection Probe); its fields (mode Baked|Realtime, refresh OnAwake|EveryFrame|ViaScripting, time_slicing, size, offset, blend_distance, intensity, box_projection, resolution, near, far) are set with editor.set_component ReflectionProbe. Realtime probes render while the game runs (scripts: probe_render(probe)). Edit mode only. Returns {started: [{entity, file, diffuse_file}], folder}.",
        params_schema: schema!({
            "probes": any!("The ReflectionProbe objects to bake (ids, names or paths; one or a list). Default: every Baked probe."),
        }),
        mutates: false,
    },
    MethodSpec {
        name: "editor.anim_clip_create",
        help: "Create a property clip (*.anim.ron, Unity's Animation clip made in the Animation window): tracks that animate any field of an object and its children (a door's Transform rotation, a light's intensity, a UI image's color, a material parameter) with curves of keys, plus animation events. Errors if the file exists. With root (an object), the clip goes on its Animation component (added when it has neither an Animation nor an Animator; its default clip when it has none, else one more of its clips). An Animator state plays one when its Motion is the clip's path (editor.set_state_motion with clip: the path). Returns the clip as editor.anim_clip_info and root.",
        params_schema: schema!({
            "path": string!("The clip file relative to assets/, e.g. 'animations/door_open.anim.ron' (.anim.ron is added when missing)."),
            "root": entity!("The object the clip animates (its tracks' object paths start there): it gets the clip on its Animation component."),
            "length": number!("Seconds (default 1)."),
            "fps": number!("Frames per second, Unity's Samples (default 60): keys snap to frames."),
            "name": string!("The clip's name (default: the file name)."),
            "wrap_mode": enumeration!("What happens at its end (default Once).", ["Once", "Loop", "PingPong", "ClampForever"]),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.anim_clip_edit",
        help: "Edit a property clip with a list of ops, applied in order and saved as one undo step (all or none). A track is one number: object (path of names below the animated root, '' = the root, 'Lid/Light'), component (short type name, e.g. Transform, PointLight, UiImage) and field (a reflect path down to one number: 'translation.y', 'intensity'; a rotation's channels are Euler degrees 'rotation.x/y/z' like Unity's; a colour's 'color.r/g/b/a'; bools, whole numbers and plain enums are stepped; '' for a component that is an enum, e.g. Visibility). Ops: {op: set_key, track (index) or object+component+field (the track is made when missing), time (seconds) or frame, value (a number, true / false, or 'current': the object's value now, needs entity), tangent?: Auto, Free, Linear, Constant or Broken, in?, out? (slopes)}; {op: add_track, object, component, field, stepped?}; {op: remove_key, track, key (index) or time / frame}; {op: move_key, track, key or time, to_time or to_frame, value?}; {op: set_tangent, track, key or time, mode, in?, out?}; {op: remove_track, track}; {op: add_event, time or frame, function (the name the object's script gets in fn on_anim_event(name, arg)), argument? (number or text), argument_type?: Float, Int, String or None}; {op: set_event, index, time?, function?, argument?}; {op: remove_event, index}; {op: set_settings, name?, length?, frame_rate?, wrap_mode?}; {op: add_property, object, component, field: a property ('rotation', 'intensity'): tracks for each of its channels with keys at 0 and at the end holding the current value; the only op of its call, needs entity}. With entity (the animated root) new tracks are checked against the object and stepped when the field is a bool, int or enum. Returns the clip as editor.anim_clip_info plus results (each op's track / key / event index); an error names the op.",
        params_schema: schema!({
            "path": string!("The clip file relative to assets/, e.g. 'animations/door_open.anim.ron'."),
            "ops": any!("The list of ops (see the help), e.g. [{op: set_key, component: Transform, field: rotation.y, time: 1.0, value: 90}]."),
            "entity": entity!("The animated root: checks new tracks and gives value 'current' and add_property."),
            "label": string!("The undo step's name (default Edit <clip>)."),
        }, required: ["path", "ops"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.anim_clip_info",
        help: "A property clip: {path, name, length, frame_rate, frames, wrap_mode, tracks: [{index, path (object), component, field, label, stepped, keys: [{time, frame, value, in_tangent, out_tangent, mode}]}], events: [{index, time, frame, function, argument}]}. With entity (the animated root) also bindings: [{track, bound, target, current (the field's value now), sampled (the curve at time, when given), error (why it can't bind: a missing object or field; it is skipped)}], problems, clips_of_entity (its Animation's clips and its Animator states' property clips) and fields (every animatable property of the object and its children: {object, component, property, kind, tracks}). open: true shows it in the Animation window (on entity); window (when the window shows it): canvas, ruler, events_row, summary rects, rows [{track, label, rect, value_field}], keys [{track, key, time, center}], summary_keys, events [{index, center}], playhead_x, origin_x / view_start / pixels_per_second (x of time t = origin_x + (t - view_start) * pixels_per_second), mode (dopesheet or curves), gesture, selection, in pixels of an editor.screenshot region=window image, for ui_click / ui_drag.",
        params_schema: schema!({
            "path": string!("The clip file relative to assets/."),
            "entity": entity!("The animated root: adds bindings, fields and clips_of_entity."),
            "time": number!("With entity: each track's sampled value at this time (seconds)."),
            "open": boolean!("Show it in the Animation window (Window > Animation)."),
        }, required: ["path"]),
        mutates: false,
    },
    MethodSpec {
        name: "editor.anim_preview",
        help: "The Animation window's Preview (Unity's): sample a property clip on its object while editing, without Play. entity (or a child of it: its animated root is used), clip (default: the object's first clip), time (seconds) or frame. The value of every property the clip animates is copied first and put back exactly when the preview ends (stop: true, Play, or another clip): the scene is not changed by previewing; undo steps, saving and Play are taken without the preview's values. record: true is Record mode (red): any change to the object or its children (Inspector, gizmo, editor.set_component, ...) while previewing becomes keys at the playhead (one undo step of the clip file; a rotation as Euler angles near the curve). play: true moves the playhead with time (the window's Play). open: true shows the Animation window. Returns {previewing, root, clip, time, frame, recording, playing, values: [{track, label, value (the field's value now)}], problems}.",
        params_schema: schema!({
            "entity": entity!("The animated object (with an Animation, or an Animator whose states play property clips)."),
            "clip": string!("The clip file relative to assets/ (default: the object's first clip)."),
            "time": number!("The playhead in seconds."),
            "frame": number!("Or: the playhead in frames."),
            "record": boolean!("Record mode on or off."),
            "play": boolean!("Move the playhead with time (true) or hold it (false)."),
            "stop": boolean!("End the preview: every animated value goes back to what it was."),
            "open": boolean!("Show the Animation window on it."),
        }),
        mutates: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn every_schema_is_a_valid_object_schema() {
        for m in METHODS {
            let v: Value = serde_json::from_str(m.params_schema)
                .unwrap_or_else(|e| panic!("{}: params_schema is not valid JSON: {e}\n{}", m.name, m.params_schema));
            assert_eq!(v["type"], "object", "{}: schema must have type object", m.name);
            let props = v["properties"].as_object().unwrap_or_else(|| panic!("{}: missing properties object", m.name));
            for (k, p) in props {
                assert!(p.is_object(), "{}: property {k} must be an object schema", m.name);
                assert!(
                    p.get("description").and_then(|d| d.as_str()).is_some_and(|d| !d.is_empty()),
                    "{}: property {k} needs a description",
                    m.name
                );
            }
            if let Some(req) = v.get("required") {
                for r in req.as_array().expect("required must be an array") {
                    let r = r.as_str().expect("required entries are strings");
                    assert!(props.contains_key(r), "{}: required '{r}' is not a property", m.name);
                }
            }
        }
    }

    #[test]
    fn names_are_unique_and_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for m in METHODS {
            assert!(m.name.starts_with("editor."), "{}", m.name);
            assert!(seen.insert(m.name), "duplicate method {}", m.name);
            assert!(!m.help.is_empty(), "{}: empty help", m.name);
            assert!(!m.help.contains("  "), "{}: help has a double space (line continuation?)", m.name);
            assert_eq!(find_by_tool_name(&tool_name(m.name)).map(|f| f.name), Some(m.name));
        }
    }

    /// `docs/LLM_CONTROL.md` embeds `methods_markdown()` between marker comments.
    /// Regenerate with `bevy-editor-mcp docs` if this fails.
    #[test]
    fn docs_method_table_is_up_to_date() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/LLM_CONTROL.md");
        let Ok(doc) = std::fs::read_to_string(path) else { return };
        let doc = doc.replace("\r\n", "\n");
        let start = "<!-- methods:start -->\n";
        let end = "<!-- methods:end -->";
        let (Some(a), Some(b)) = (doc.find(start), doc.find(end)) else {
            panic!("docs/LLM_CONTROL.md lacks the methods:start/methods:end markers");
        };
        assert_eq!(
            &doc[a + start.len()..b],
            methods_markdown(),
            "docs/LLM_CONTROL.md method table is stale: replace it with the output of `bevy-editor-mcp docs`"
        );
    }
}
