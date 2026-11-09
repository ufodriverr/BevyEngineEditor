//! Everything a script can call: the Rhai engine with the entity API (`this.*`),
//! math, input, spawning, messages, components and physics registered.

use super::*;

/// Argument names for the signatures the Code tab and `editor.script_api`
/// show (Rhai only knows the types): (function, names) per number of
/// arguments; methods without `this`. A test checks that every function with
/// arguments is listed and every row matches a function.
pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[
    // Math and vectors
    ("vec3", &["x", "y", "z"]),
    ("vec3", &["value"]),
    ("clamp", &["value", "min", "max"]),
    ("lerp", &["a", "b", "t"]),
    ("min", &["a", "b"]),
    ("max", &["a", "b"]),
    ("deg", &["radians"]),
    ("rad", &["degrees"]),
    ("random_range", &["min", "max"]),
    ("dot", &["a", "b"]),
    ("cross", &["a", "b"]),
    ("distance", &["a", "b"]),
    // Input
    ("key_pressed", &["key"]),
    ("key_just_pressed", &["key"]),
    ("mouse_pressed", &["button"]),
    ("mouse_just_pressed", &["button"]),
    ("axis", &["negative_key", "positive_key"]),
    ("action_pressed", &["action"]),
    ("action_just_pressed", &["action"]),
    ("action_just_released", &["action"]),
    ("action_value", &["action"]),
    ("action_vector", &["action"]),
    ("action_started", &["action"]),
    ("action_performed", &["action"]),
    ("action_canceled", &["action"]),
    ("action_phase", &["action"]),
    ("action_performed_by", &["action"]),
    ("action_direction_pressed", &["action", "direction"]),
    ("action_direction_just_pressed", &["action", "direction"]),
    ("action_direction_just_released", &["action", "direction"]),
    ("lock_cursor", &["locked"]),
    ("set_fullscreen", &["on"]),
    ("after", &["seconds", "function"]),
    ("every", &["seconds", "function"]),
    ("cancel", &["function"]),
    ("screen_ray", &["screen_point"]),
    ("world_to_screen", &["world_point"]),
    // Data kept across scenes
    ("global_set", &["name", "value"]),
    ("global_get", &["name"]),
    ("global_get", &["name", "default"]),
    ("global_has", &["name"]),
    // Scene
    ("find", &["name"]),
    ("find_all", &["name_prefix"]),
    ("find_with_tag", &["tag"]),
    ("instantiate", &["kind_or_path"]),
    ("instantiate", &["kind_or_path", "position"]),
    ("destroy", &["entity"]),
    ("param", &["name", "default"]),
    // Messages and game events
    ("send", &["to", "message", "data"]),
    ("broadcast", &["message", "data"]),
    ("emit", &["event"]),
    ("emit", &["event", "data"]),
    ("play_sound", &["path"]),
    ("set_text", &["target", "text"]),
    ("set_bar", &["target", "value"]),
    ("floating_text", &["position", "text"]),
    ("floating_text", &["position", "text", "options"]),
    ("hit_marker", &["target"]),
    // Camera
    ("camera_impulse", &["strength", "duration"]),
    ("camera_impulse", &["strength", "duration", "position"]),
    ("generate_impulse", &["source"]),
    ("camera_aim", &["on"]),
    ("camera_look", &["direction"]),
    ("camera_face", &["direction"]),
    // Lighting
    ("probe_render", &["probe"]),
    ("load_scene", &["scene"]),
    // Terrain
    ("terrain_height", &["x", "z"]),
    ("terrain_height", &["position"]),
    ("terrain_normal", &["x", "z"]),
    // this.
    ("translate", &["offset"]),
    ("translate_local", &["offset"]),
    ("rotate_x", &["degrees"]),
    ("rotate_y", &["degrees"]),
    ("rotate_z", &["degrees"]),
    ("look_at", &["point"]),
    ("distance_to", &["other"]),
    ("child", &["path"]),
    ("get", &["component"]),
    ("set", &["component", "fields"]),
    ("add", &["component"]),
    ("remove", &["component"]),
    ("has_component", &["component"]),
    ("has", &["variable"]),
];

/// Rhai's own functions worth knowing in game scripts (listed by
/// `editor.script_api` and completed in the Code tab with Rhai's signatures).
pub(crate) const RHAI_BUILTINS: &[(&str, &str)] = &[
    // Math (degrees are not built in: to_radians / to_degrees convert)
    ("sin", "Rhai: sine of an angle in radians."),
    ("cos", "Rhai: cosine of an angle in radians."),
    ("tan", "Rhai: tangent of an angle in radians."),
    ("asin", "Rhai: arc sine, in radians."),
    ("acos", "Rhai: arc cosine, in radians."),
    ("atan", "Rhai: arc tangent, in radians; atan(y, x) gives the angle of a 2D direction."),
    ("to_radians", "Rhai: degrees to radians."),
    ("to_degrees", "Rhai: radians to degrees."),
    ("sqrt", "Rhai: square root."),
    ("exp", "Rhai: e to the power of x."),
    ("ln", "Rhai: natural logarithm."),
    ("log", "Rhai: base-10 logarithm, or log(x, base)."),
    ("abs", "Rhai: absolute value."),
    ("sign", "Rhai: -1, 0 or 1."),
    ("floor", "Rhai: round down."),
    ("ceiling", "Rhai: round up."),
    ("round", "Rhai: round to the nearest whole number."),
    ("min", "Rhai: the smaller of two numbers (or strings)."),
    ("max", "Rhai: the larger of two numbers (or strings)."),
    ("PI", "Rhai: the number pi, PI()."),
    ("E", "Rhai: Euler's number, E()."),
    ("to_int", "Rhai: a number as a whole number (cuts off the fraction)."),
    ("parse_int", "Rhai: a whole number from a string, e.g. parse_int(\"42\")."),
    ("parse_float", "Rhai: a decimal number from a string."),
    ("is_nan", "Rhai: whether a number is NaN."),
    // Strings
    ("len", "Rhai: number of characters / items / entries."),
    ("is_empty", "Rhai: whether a string, array or map has nothing in it."),
    ("contains", "Rhai: whether a string has a substring / character, an array has a value, or a map has a key."),
    ("starts_with", "Rhai: whether a string starts with another."),
    ("ends_with", "Rhai: whether a string ends with another."),
    ("index_of", "Rhai: position of a substring / character / value, or -1."),
    ("sub_string", "Rhai: part of a string, sub_string(start, length)."),
    ("split", "Rhai: split a string into an array, e.g. s.split(\",\")."),
    ("trim", "Rhai: remove spaces at both ends (in place)."),
    ("to_upper", "Rhai: upper-case copy."),
    ("to_lower", "Rhai: lower-case copy."),
    ("replace", "Rhai: replace every occurrence (in place)."),
    ("pad", "Rhai: pad a string or array to a length with a value (in place)."),
    ("to_string", "Rhai: any value as text."),
    // Arrays
    ("push", "Rhai: add a value to the end of an array."),
    ("pop", "Rhai: remove and return the last value."),
    ("shift", "Rhai: remove and return the first value."),
    ("insert", "Rhai: insert a value at a position."),
    ("remove", "Rhai: remove the value at a position (arrays) or a key (maps); returns it."),
    ("clear", "Rhai: remove everything."),
    ("reverse", "Rhai: reverse an array (in place)."),
    ("sort", "Rhai: sort an array (in place), optionally with a compare fn."),
    ("filter", "Rhai: a copy with the items a fn keeps, e.g. a.filter(|x| x > 2)."),
    ("map", "Rhai: a copy with every item passed through a fn, e.g. a.map(|x| x * 2)."),
    ("reduce", "Rhai: fold an array into one value with a fn, e.g. a.reduce(|sum, x| sum + x, 0)."),
    ("some", "Rhai: whether a fn returns true for any item."),
    ("all", "Rhai: whether a fn returns true for every item."),
    ("find", "Rhai: the first item a fn returns true for, or ()."),
    ("extract", "Rhai: a copy of part of an array, extract(start, length)."),
    // Maps
    ("keys", "Rhai: a map's keys as an array."),
    ("values", "Rhai: a map's values as an array."),
];

/// What each function, method and property does, for the Code tab's hover
/// card, completion and `editor.script_api` (one line each; the physics ones
/// are in `physics::DOCS`). A test checks that every API entry has one.
pub(crate) const DOCS: &[(&str, &str)] = &[
    // Math and vectors
    ("vec3", "A 3D vector: vec3(x, y, z), or vec3(v) for all three. Supports + - * /, .x .y .z, length(), normalized()."),
    ("clamp", "The value limited to min..max."),
    ("lerp", "Blend from a to b by t (0 = a, 1 = b); numbers or vectors."),
    ("min", "The smaller of two numbers."),
    ("max", "The larger of two numbers."),
    ("deg", "Radians to degrees."),
    ("rad", "Degrees to radians."),
    ("random", "A random number in 0..1."),
    ("random_range", "A random number in min..max."),
    ("dot", "Dot product of two vectors (1 = same direction, 0 = perpendicular for unit vectors)."),
    ("cross", "Cross product: a vector perpendicular to both."),
    ("distance", "Distance between two points."),
    ("length", "Length of the vector."),
    ("normalized", "The vector scaled to length 1 (same direction)."),
    ("x", "The vector's X component."),
    ("y", "The vector's Y component (up)."),
    ("z", "The vector's Z component."),
    ("to_string", "The value as text (print does this for you)."),
    ("to_debug", "The value as text with type details."),
    // Time
    ("time", "Seconds since the app started."),
    ("delta_time", "Seconds since the previous frame: multiply speeds by it for frame-rate-independent movement."),
    ("play_time", "Seconds since Play started."),
    ("after", "Call one of this script's functions (no arguments) once, this many seconds from now (Unity's Invoke), e.g. after(2.0, \"explode\"). after(0, ..) calls it at the end of this frame."),
    ("every", "Call one of this script's functions (no arguments) every N seconds (Unity's InvokeRepeating), e.g. every(1.0, \"tick\"); the first call is N seconds from now."),
    ("cancel", "Stop this script's pending after / every calls of that function (Unity's CancelInvoke)."),
    // Input
    ("key_pressed", "True while a key is held: letters, digits, Space, Enter, Escape, Up/Down/Left/Right, Shift, Ctrl, Alt, or Bevy KeyCode names (F1, ArrowUp...)."),
    ("key_just_pressed", "True on the frame a key went down (key names as for key_pressed)."),
    ("mouse_pressed", "True while a mouse button is held: Left, Right or Middle."),
    ("mouse_just_pressed", "True on the frame a mouse button went down: Left, Right or Middle."),
    ("axis", "-1, 0 or +1 from two keys, e.g. axis(\"A\", \"D\") for left / right."),
    ("action_pressed", "True while an input action (Project Settings > Input: Jump, Attack, Sprint...) is pressed by any of its keys, mouse or gamepad buttons, e.g. action_pressed(\"Jump\"). Prefer actions over keys: rebinding and gamepads need no script change."),
    ("action_just_pressed", "True on the frame an input action was pressed, e.g. action_just_pressed(\"Jump\")."),
    ("action_just_released", "True on the frame an input action was let go."),
    ("action_value", "A Button or Axis input action's value: 0..1 for a button (triggers are analog), -1..1 for an axis."),
    ("action_vector", "A Vector2 input action's direction as vec3(x, y, 0), x right and y up, each -1..1, e.g. action_vector(\"Move\") from WASD, arrows or the left stick. \"Look\" gives the mouse movement in pixels (y up) or the right stick."),
    ("action_started", "True on the frame an input action's interaction started (a press began: the first tap of a double tap, the start of a hold). Unity's started."),
    ("action_performed", "True on the frame an input action performed (Unity's WasPerformedThisFrame): with its interactions (Project Settings > Input: Press, Hold, Tap, Slow Tap, Multi Tap) the tap, the hold's time, the double tap; without, a button performs when pressed. Use it as if action_performed(\"Sprint\") { ... } in update()."),
    ("action_canceled", "True on the frame an input action's interactions gave up (Unity's canceled): a hold let go early or after it performed, a tap held too long, a double tap's second tap too late."),
    ("action_phase", "An input action's phase: \"Waiting\", \"Started\" (a press is going, e.g. a hold not long enough yet) or \"Performed\" (staying performed while held)."),
    ("action_performed_by", "Which interaction performed the input action this frame: \"Tap\", \"Hold\", \"Press\", \"SlowTap\", \"MultiTap\", \"Default\", or \"\" when it didn't perform. Tells a click from a held press when an action has both Tap and Hold."),
    ("action_direction_pressed", "True while one direction of a Vector2 (or Axis) input action is held: \"up\", \"down\", \"left\", \"right\" (an Axis: \"negative\", \"positive\"), e.g. action_direction_pressed(\"Move\", \"left\") for A of WASD or the stick pushed left past half way."),
    ("action_direction_just_pressed", "True on the frame one direction of a Vector2 (or Axis) input action went down, e.g. action_direction_just_pressed(\"Move\", \"left\"): A just pressed, while W may stay held (a dodge after a jump)."),
    ("action_direction_just_released", "True on the frame one direction of a Vector2 (or Axis) input action was let go."),
    ("mouse_delta", "How far the mouse moved this frame in pixels, as vec3(x, y, 0) with y down; for mouse-look. Zero while the game doesn't have the input focus."),
    ("lock_cursor", "Lock and hide the cursor for mouse-look (true) or free it (false). In the editor the cursor is freed whenever the game loses the input focus (Escape)."),
    ("set_fullscreen", "Fullscreen (true) or a window (false), like Unity's Screen.fullScreen. In the editor the Game view is maximized instead (Stop restores the layout)."),
    ("fullscreen", "Whether the game is fullscreen (in the editor: whether the Game view is maximized)."),
    ("mouse_position", "The cursor in the game's window as vec3(x, y, 0), pixels from the top left (Bevy's convention; Unity's Input.mousePosition counts from the bottom), or () when it is outside. In the editor: the Game view, in the game's own pixels."),
    ("screen_size", "The game's window size in pixels as vec3(width, height, 0). In the editor: the project's window height (however big the Game view is), and the width of the Game view's shape with Free Aspect."),
    ("mouse_ray", "The ray from the game camera through the cursor as #{ origin, direction } (Unity's ScreenPointToRay(mousePosition)), or () when the cursor is outside or there is no camera. Pair it with raycast(r.origin, r.direction, 100.0) to click objects."),
    ("screen_ray", "The ray from the game camera through a screen point (pixels from the top left) as #{ origin, direction }, or ()."),
    ("world_to_screen", "Where a world point is on the game's screen as vec3(x, y, 0) in pixels from the top left, or () when it is behind the camera."),
    // Data kept across scenes
    ("global_set", "Store a value under a name for every script, kept across load_scene and reload_scene (cleared when Play stops), e.g. global_set(\"class\", \"warden\")."),
    ("global_get", "A value stored with global_set, or the default (or ()) when there is none."),
    ("global_has", "Whether a value is stored under that name with global_set."),
    // Scene
    ("find", "The first entity with this name, or () when there is none. For a prefab instance it is the prefab's own root (where its scripts run)."),
    ("find_all", "An array of the entities whose name starts with the prefix (prefab instances count once, as their prefab's root)."),
    ("instantiate", "Create a primitive (cube, sphere, plane, cylinder, capsule, cone, torus), a model (\"models/tree.glb\") or a prefab (\"prefabs/Lamp.scn.ron\"), optionally at a position; like Unity's Instantiate. Returns the entity: for a prefab, the copy of the file's root object with its scripts and children (`spawn` is a reserved word in Rhai)."),
    ("destroy", "Despawn an entity at the end of the frame."),
    ("param", "A parameter with a default, shown and edited in the Inspector (Script > params), e.g. let speed = param(\"speed\", 3.0)."),
    // Messages and game events
    ("send", "Send a message to one entity (or the entity with that name); its script gets it next frame in fn on_message(name, data, sender)."),
    ("broadcast", "Send a message to every script; they get it next frame in fn on_message(name, data, sender)."),
    ("emit", "Trigger a built-in game event, e.g. emit(\"play_animation\", \"Door\") or emit(\"burst\", #{ target: \"Sparkle\", count: 40 })."),
    ("play_sound", "Play a sound file once, e.g. play_sound(\"audio/coin.ogg\")."),
    ("set_text", "Set the text of the HudText on the object with this name, or on an entity: set_text(this, \"HP 3\")."),
    ("set_bar", "Set how full the HudBar on the object with this name (or on an entity) is, 0..1, e.g. set_bar(\"HpBar\", hp / max_hp)."),
    ("floating_text", "Text that rises and fades at a world point, e.g. a damage number: floating_text(target.position + vec3(0.0, 2.0, 0.0), 25). Options: #{ color: vec3(1.0, 0.3, 0.2), size: 30.0, duration: 0.8, rise: 50.0 }."),
    ("hit_marker", "Flash the HudHitMarker (an X round the crosshair): every one, or the one on the object with this name or on an entity."),
    // Camera
    ("camera_impulse", "Shake the game camera (Cinemachine Impulse): camera_impulse(strength, seconds), 1.0 is a firm hit; with a position it fades with the camera's distance from it. The camera needs CameraEffects (impulse_gain)."),
    ("generate_impulse", "Fire the CameraImpulseSource on this object (or the object with this name) at its position, e.g. generate_impulse(this)."),
    ("camera_aim", "Aim mode on the ThirdPersonCamera on (true) or off (false): it blends to its aim field of view, distance, shoulder and mouse sensitivity."),
    ("camera_look", "Turn the ThirdPersonCamera to look along a world direction (yaw and pitch), e.g. camera_look(this.forward)."),
    ("camera_face", "Turn the ThirdPersonCamera to face a world direction on the ground (yaw only; the pitch stays), e.g. after a respawn."),
    ("camera_reset", "Put the ThirdPersonCamera back as Play started it: behind its target, start pitch and distance, no aim, no glide."),
    // Lighting
    ("probe_render", "Render a Realtime ReflectionProbe now (Unity's RenderProbe, for Refresh Mode Via Scripting): the object with this name or an entity, e.g. probe_render(\"Hall Probe\"). To change the time of day, turn the sun: the procedural sky and its light follow."),
    // Scenes
    ("load_scene", "Switch to another scene at the start of the next frame: a path, load_scene(\"scenes/level2.scn.ron\"), or its index in File > Build Settings, load_scene(1) (0 is the startup scene). In the editor, Stop returns to the scene you were editing."),
    ("scene_count", "How many scenes File > Build Settings lists (the startup scene is index 0)."),
    ("scene_index", "The running scene's index in File > Build Settings, or -1 when it isn't listed."),
    ("reload_scene", "Start the current scene over (e.g. after game over), as it was when it was loaded."),
    ("quit", "Quit the game at the end of this frame. In the editor it stops Play instead (like Unity's Application.Quit)."),
    ("current_scene", "The running scene's path relative to assets, e.g. \"scenes/level1.scn.ron\" (empty for an editor scene that was never saved)."),
    // this.
    ("position", "Local position (relative to the parent); get / set."),
    ("rotation", "Local rotation as Euler degrees (x = pitch, y = yaw, z = roll); get / set."),
    ("scale", "Local scale; get / set."),
    ("world_position", "Position in world space; get / set (for a child object it moves the local position to match)."),
    ("world_rotation", "Rotation in world space as Euler degrees (x = pitch, y = yaw, z = roll); get / set."),
    ("forward", "The direction the entity faces (its -Z axis), world space."),
    ("right", "The entity's right (+X axis), world space."),
    ("up", "The entity's up (+Y axis), world space."),
    ("color", "The MaterialSpec base color as vec3 rgb 0..1; get / set."),
    ("visible", "Shown or hidden; get / set."),
    ("tag", "The object's tag (Project Settings > Tags; Unity's GameObject.tag), \"Untagged\" without one; get / set, e.g. if other.tag == \"Player\" { .. }."),
    ("find_with_tag", "An array of the entities with this tag (Unity's FindGameObjectsWithTag), e.g. find_with_tag(\"Enemy\")."),
    ("terrain_height", "The world height of the terrain surface under a point, terrain_height(x, z) or terrain_height(position) (its y is ignored); the highest terrain where several overlap, () where there is none (Unity's Terrain.SampleHeight, in world units). E.g. this.position = vec3(p.x, terrain_height(p.x, p.z), p.z)."),
    ("terrain_normal", "The terrain's surface normal (unit vec3, world space) under a point, terrain_normal(x, z); () where there is no terrain."),
    ("name", "The entity's name."),
    ("id", "The entity's id (a number)."),
    ("exists", "False once the entity has been despawned."),
    ("translate", "Move by an offset along the world axes."),
    ("translate_local", "Move by an offset along the entity's own axes."),
    ("rotate_x", "Rotate around the local X axis (pitch) by degrees."),
    ("rotate_y", "Rotate around the local Y axis (yaw) by degrees."),
    ("rotate_z", "Rotate around the local Z axis (roll) by degrees."),
    ("look_at", "Turn to face a point in world space."),
    ("distance_to", "World distance to another entity."),
    ("parent", "The parent entity, or () at the top of the hierarchy; set it to move the object under another (it keeps its local position, like Unity's SetParent(parent, false)) or to () to put it at the top. A UI prefab goes under a canvas: let m = instantiate(\"prefabs/Menu.scn.ron\"); m.parent = find(\"Canvas\")."),
    ("children", "The entity's direct children as an array of entities."),
    ("child", "The entity below this one with that name (nearest first), or a path of child names like \"Arm/Hand\"; () when there is none (Unity's transform.Find)."),
    ("get", "A component as a map, or () when missing, e.g. this.get(\"PointLight\").intensity."),
    ("set", "Merge fields into a component (added from its defaults when missing), e.g. this.set(\"MaterialSpec\", #{ metallic: 1.0 })."),
    ("add", "Add a component with its default values, by name (\"PointLight\")."),
    ("remove", "Remove a component."),
    ("has_component", "Whether the entity has the component."),
    ("has", "Whether a custom variable (this.anything = ...) has been set."),
];

/// The terrain under world (x, z) while scripts run (None between runs, or off every terrain).
fn terrain_sample(c: &Shared, x: f64, z: f64) -> Option<editor_runtime::terrain::TerrainSample> {
    let g = lock(c);
    let world = g.world?;
    // SAFETY: see components::WorldPtr.
    let world = unsafe { &*world.0 };
    editor_runtime::terrain::sample_world(world, x as f32, z as f32)
}

/// `terrain_height(x, z)`: the surface's world height, or ().
fn terrain_height_of(c: &Shared, x: f64, z: f64) -> Dynamic {
    match terrain_sample(c, x, z) {
        Some(s) => Dynamic::from(s.height as f64),
        None => Dynamic::UNIT,
    }
}

impl ScriptHost {
    /// An engine with every script function registered (they share `ctx`).
    pub(super) fn build_engine(ctx: &Shared) -> Engine {
        let mut engine = Engine::new();
        engine.set_max_operations(2_000_000);
        engine.set_max_call_levels(64);
        // Rhai's debug-build defaults (32 / 16) reject ordinary code such as a string
        // interpolation inside two nested `if`s in a function.
        engine.set_max_expr_depths(128, 128);
        {
            let c = ctx.clone();
            engine.on_print(move |s| {
                let script = lock(&c).current_script.clone();
                info!(target: "script", "[{script}] {s}");
            });
            let c = ctx.clone();
            engine.on_debug(move |s, _src, pos| {
                let script = lock(&c).current_script.clone();
                debug!(target: "script", "[{script}:{pos}] {s}");
            });
        }

        // ---- Vec3 ---------------------------------------------------------
        engine
            .register_type_with_name::<Vec3>("Vec3")
            .register_fn("vec3", |x: f64, y: f64, z: f64| Vec3::new(x as f32, y as f32, z as f32))
            .register_fn("vec3", |x: i64, y: i64, z: i64| Vec3::new(x as f32, y as f32, z as f32))
            .register_fn("vec3", |v: f64| Vec3::splat(v as f32))
            .register_get_set("x", |v: &mut Vec3| v.x as f64, |v: &mut Vec3, x: f64| v.x = x as f32)
            .register_get_set("y", |v: &mut Vec3| v.y as f64, |v: &mut Vec3, y: f64| v.y = y as f32)
            .register_get_set("z", |v: &mut Vec3| v.z as f64, |v: &mut Vec3, z: f64| v.z = z as f32)
            .register_fn("+", |a: Vec3, b: Vec3| a + b)
            .register_fn("-", |a: Vec3, b: Vec3| a - b)
            .register_fn("-", |a: Vec3| -a)
            .register_fn("*", |a: Vec3, s: f64| a * s as f32)
            .register_fn("*", |s: f64, a: Vec3| a * s as f32)
            .register_fn("*", |a: Vec3, b: Vec3| a * b)
            .register_fn("/", |a: Vec3, s: f64| a / s as f32)
            .register_fn("==", |a: Vec3, b: Vec3| a == b)
            .register_fn("length", |v: &mut Vec3| v.length() as f64)
            .register_fn("normalized", |v: &mut Vec3| v.normalize_or_zero())
            .register_fn("dot", |a: Vec3, b: Vec3| a.dot(b) as f64)
            .register_fn("cross", |a: Vec3, b: Vec3| a.cross(b))
            .register_fn("lerp", |a: Vec3, b: Vec3, t: f64| a.lerp(b, t as f32))
            .register_fn("distance", |a: Vec3, b: Vec3| a.distance(b) as f64)
            .register_fn("to_string", |v: &mut Vec3| format!("({:.3}, {:.3}, {:.3})", v.x, v.y, v.z))
            .register_fn("to_debug", |v: &mut Vec3| format!("vec3({:.3}, {:.3}, {:.3})", v.x, v.y, v.z));

        // ---- math helpers --------------------------------------------------
        engine
            .register_fn("lerp", |a: f64, b: f64, t: f64| a + (b - a) * t)
            .register_fn("clamp", |v: f64, lo: f64, hi: f64| v.clamp(lo, hi))
            .register_fn("max", |a: f64, b: f64| a.max(b))
            .register_fn("min", |a: f64, b: f64| a.min(b))
            .register_fn("deg", |rad: f64| rad.to_degrees())
            .register_fn("rad", |deg: f64| deg.to_radians());
        {
            let c = ctx.clone();
            engine.register_fn("random", move || {
                let mut g = lock(&c);
                g.rng ^= g.rng << 13;
                g.rng ^= g.rng >> 7;
                g.rng ^= g.rng << 17;
                (g.rng >> 11) as f64 / (1u64 << 53) as f64
            });
            let c = ctx.clone();
            engine.register_fn("random_range", move |lo: f64, hi: f64| {
                let mut g = lock(&c);
                g.rng ^= g.rng << 13;
                g.rng ^= g.rng >> 7;
                g.rng ^= g.rng << 17;
                lo + (hi - lo) * ((g.rng >> 11) as f64 / (1u64 << 53) as f64)
            });
        }

        // ---- time & input --------------------------------------------------
        {
            let c = ctx.clone();
            engine.register_fn("time", move || lock(&c).time);
            let c = ctx.clone();
            engine.register_fn("delta_time", move || lock(&c).dt);
            let c = ctx.clone();
            engine.register_fn("play_time", move || lock(&c).play_time);
            // Inspector-editable parameters: `let speed = param("speed", 3.0);`.
            let c = ctx.clone();
            engine.register_fn("param", move |name: &str, default: Dynamic| -> Dynamic {
                let g = lock(&c);
                match g.params.get(&g.current_entity).and_then(|p| p.get(name)) {
                    Some(v) => params::to_dynamic(v, &default),
                    None => default,
                }
            });
            let c = ctx.clone();
            engine.register_fn("key_pressed", move |k: &str| lock(&c).keys_down.contains(&normalize_key(k)));
            let c = ctx.clone();
            engine.register_fn("key_just_pressed", move |k: &str| lock(&c).keys_just.contains(&normalize_key(k)));
            let c = ctx.clone();
            engine.register_fn("mouse_pressed", move |b: &str| lock(&c).mouse_down.iter().any(|m| m.eq_ignore_ascii_case(b)));
            let c = ctx.clone();
            engine.register_fn("mouse_just_pressed", move |b: &str| {
                lock(&c).mouse_just.iter().any(|m| m.eq_ignore_ascii_case(b))
            });
            let c = ctx.clone();
            engine.register_fn("action_pressed", move |a: &str| action(&lock(&c), a).map(|s| s.pressed));
            let c = ctx.clone();
            engine.register_fn("action_just_pressed", move |a: &str| action(&lock(&c), a).map(|s| s.just_pressed));
            let c = ctx.clone();
            engine.register_fn("action_just_released", move |a: &str| action(&lock(&c), a).map(|s| s.just_released));
            let c = ctx.clone();
            engine.register_fn("action_value", move |a: &str| action(&lock(&c), a).map(|s| s.value.x as f64));
            let c = ctx.clone();
            engine.register_fn("action_vector", move |a: &str| action(&lock(&c), a).map(|s| Vec3::new(s.value.x, s.value.y, 0.0)));
            let c = ctx.clone();
            engine.register_fn("action_started", move |a: &str| action(&lock(&c), a).map(|s| s.started));
            let c = ctx.clone();
            engine.register_fn("action_performed", move |a: &str| action(&lock(&c), a).map(|s| s.performed));
            let c = ctx.clone();
            engine.register_fn("action_canceled", move |a: &str| action(&lock(&c), a).map(|s| s.canceled));
            let c = ctx.clone();
            engine.register_fn("action_phase", move |a: &str| action(&lock(&c), a).map(|s| format!("{:?}", s.phase)));
            let c = ctx.clone();
            engine.register_fn("action_performed_by", move |a: &str| {
                action(&lock(&c), a).map(|s| s.performed_by.map_or(String::new(), |k| format!("{k:?}")))
            });
            let c = ctx.clone();
            engine.register_fn("action_direction_pressed", move |a: &str, d: &str| {
                action_direction(&lock(&c), a, d).map(|(s, i)| s.directions.pressed[i])
            });
            let c = ctx.clone();
            engine.register_fn("action_direction_just_pressed", move |a: &str, d: &str| {
                action_direction(&lock(&c), a, d).map(|(s, i)| s.directions.just_pressed[i])
            });
            let c = ctx.clone();
            engine.register_fn("action_direction_just_released", move |a: &str, d: &str| {
                action_direction(&lock(&c), a, d).map(|(s, i)| s.directions.just_released[i])
            });
            let c = ctx.clone();
            engine.register_fn("axis", move |neg: &str, pos: &str| {
                let g = lock(&c);
                let n = g.keys_down.contains(&normalize_key(neg)) as i32;
                let p = g.keys_down.contains(&normalize_key(pos)) as i32;
                (p - n) as f64
            });
        }

        // ---- timers (Unity's Invoke / InvokeRepeating / CancelInvoke) ---------
        {
            let c = ctx.clone();
            engine.register_fn("after", move |seconds: f64, f: &str| add_timer(&c, seconds, f, false));
            let c = ctx.clone();
            engine.register_fn("after", move |seconds: i64, f: &str| add_timer(&c, seconds as f64, f, false));
            let c = ctx.clone();
            engine.register_fn("every", move |seconds: f64, f: &str| add_timer(&c, seconds, f, true));
            let c = ctx.clone();
            engine.register_fn("every", move |seconds: i64, f: &str| add_timer(&c, seconds as f64, f, true));
            let c = ctx.clone();
            engine.register_fn("cancel", move |f: &str| {
                let mut g = lock(&c);
                let id = g.current_entity;
                if let Some(list) = g.timers.get_mut(&id) {
                    list.retain(|t| t.function != f);
                }
            });
        }

        // ---- mouse-look and data kept across scenes --------------------------
        {
            let c = ctx.clone();
            engine.register_fn("mouse_delta", move || {
                let d = lock(&c).mouse_delta;
                Vec3::new(d.x, d.y, 0.0)
            });
            let c = ctx.clone();
            engine.register_fn("lock_cursor", move |on: bool| lock(&c).cursor_lock = Some(on));
            let c = ctx.clone();
            engine.register_fn("set_fullscreen", move |on: bool| lock(&c).fullscreen_request = Some(on));
            let c = ctx.clone();
            engine.register_fn("fullscreen", move || lock(&c).screen.fullscreen);
            let c = ctx.clone();
            engine.register_fn("mouse_position", move || {
                lock(&c).screen.cursor.map(|p| Dynamic::from(Vec3::new(p.x, p.y, 0.0))).unwrap_or(Dynamic::UNIT)
            });
            let c = ctx.clone();
            engine.register_fn("screen_size", move || {
                let s = lock(&c).screen.size;
                Vec3::new(s.x, s.y, 0.0)
            });
            let c = ctx.clone();
            engine.register_fn("mouse_ray", move || {
                let g = lock(&c);
                g.screen.cursor.map(|p| g.screen.ray(p)).unwrap_or(Dynamic::UNIT)
            });
            let c = ctx.clone();
            engine.register_fn("screen_ray", move |p: Vec3| lock(&c).screen.ray(Vec2::new(p.x, p.y)));
            let c = ctx.clone();
            engine.register_fn("world_to_screen", move |p: Vec3| lock(&c).screen.to_screen(p));
            let c = ctx.clone();
            engine.register_fn("global_set", move |name: &str, value: Dynamic| {
                lock(&c).globals.insert(name.into(), value);
            });
            let c = ctx.clone();
            engine.register_fn("global_get", move |name: &str| lock(&c).globals.get(name).cloned().unwrap_or(Dynamic::UNIT));
            let c = ctx.clone();
            engine.register_fn("global_get", move |name: &str, default: Dynamic| {
                lock(&c).globals.get(name).cloned().unwrap_or(default)
            });
            let c = ctx.clone();
            engine.register_fn("global_has", move |name: &str| lock(&c).globals.contains_key(name));
        }

        // ---- entities ------------------------------------------------------
        engine.register_type_with_name::<ScriptEntity>("Entity");
        macro_rules! with_entity {
            ($c:expr, $e:expr, |$d:ident| $body:expr) => {{
                let mut g = lock(&$c);
                match g.entities.get_mut(&$e.id) {
                    Some($d) => Ok($body),
                    None => Err(err(format!("entity {} no longer exists", $e.id))),
                }
            }};
        }
        {
            let c = ctx.clone();
            engine.register_get("id", |e: &mut ScriptEntity| e.id as i64);
            engine.register_fn("==", |a: ScriptEntity, b: ScriptEntity| a.id == b.id);
            engine.register_fn("to_string", |e: &mut ScriptEntity| format!("Entity({})", e.id));
            let c2 = c.clone();
            engine.register_get("name", move |e: &mut ScriptEntity| -> Result<ImmutableString, Box<EvalAltResult>> {
                with_entity!(c2, e, |d| d.name.clone().into())
            });
            let c2 = c.clone();
            engine.register_get("exists", move |e: &mut ScriptEntity| {
                let g = lock(&c2);
                g.entities.contains_key(&e.id) && !g.destroy.contains(&e.id)
            });
            let c2 = c.clone();
            engine.register_get_set(
                "position",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                        with_entity!(c3, e, |d| d.transform.translation)
                    }
                },
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.transform.translation = v;
                        d.dirty_transform = true;
                    })
                },
            );
            let c2 = c.clone();
            engine.register_get_set(
                "world_position",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> { with_entity!(c3, e, |d| d.world_position()) }
                },
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> { with_entity!(c2, e, |d| d.set_world_position(v)) },
            );
            let c2 = c.clone();
            engine.register_get_set(
                "world_rotation",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                        with_entity!(c3, e, |d| euler_degrees(d.world_rotation()))
                    }
                },
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| d.set_world_rotation(from_euler_degrees(v)))
                },
            );
            let c2 = c.clone();
            engine.register_get_set(
                "scale",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                        with_entity!(c3, e, |d| d.transform.scale)
                    }
                },
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.transform.scale = v;
                        d.dirty_transform = true;
                    })
                },
            );
            // Rotation as Euler degrees (x = pitch, y = yaw, z = roll).
            let c2 = c.clone();
            engine.register_get_set(
                "rotation",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                        with_entity!(c3, e, |d| euler_degrees(d.transform.rotation))
                    }
                },
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.transform.rotation = from_euler_degrees(v);
                        d.dirty_transform = true;
                    })
                },
            );
            for (prop, dir) in [("forward", Vec3::NEG_Z), ("right", Vec3::X), ("up", Vec3::Y)] {
                let c2 = c.clone();
                engine.register_get(prop, move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| d.world_rotation() * dir)
                });
            }
            let c2 = c.clone();
            engine.register_get_set(
                "color",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<Vec3, Box<EvalAltResult>> {
                        with_entity!(c3, e, |d| {
                            let s = d.color.unwrap_or(Color::WHITE).to_srgba();
                            Vec3::new(s.red, s.green, s.blue)
                        })
                    }
                },
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.color = Some(Color::srgb(v.x, v.y, v.z));
                        d.dirty_color = true;
                    })
                },
            );
            let c2 = c.clone();
            engine.register_get_set(
                "tag",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<ImmutableString, Box<EvalAltResult>> { with_entity!(c3, e, |d| d.tag.clone().into()) }
                },
                move |e: &mut ScriptEntity, v: ImmutableString| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.tag = v.to_string();
                        d.dirty_tag = true;
                    })
                },
            );
            let c2 = c.clone();
            engine.register_get_set(
                "visible",
                {
                    let c3 = c2.clone();
                    move |e: &mut ScriptEntity| -> Result<bool, Box<EvalAltResult>> { with_entity!(c3, e, |d| d.visible) }
                },
                move |e: &mut ScriptEntity, v: bool| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.visible = v;
                        d.dirty_visible = true;
                    })
                },
            );
            let c2 = c.clone();
            engine.register_fn("translate", move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                with_entity!(c2, e, |d| {
                    d.transform.translation += v;
                    d.dirty_transform = true;
                })
            });
            let c2 = c.clone();
            engine.register_fn(
                "translate_local",
                move |e: &mut ScriptEntity, v: Vec3| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        let r = d.transform.rotation;
                        d.transform.translation += r * v;
                        d.dirty_transform = true;
                    })
                },
            );
            for (name, axis) in [("rotate_x", Vec3::X), ("rotate_y", Vec3::Y), ("rotate_z", Vec3::Z)] {
                let c2 = c.clone();
                engine.register_fn(name, move |e: &mut ScriptEntity, deg: f64| -> Result<(), Box<EvalAltResult>> {
                    with_entity!(c2, e, |d| {
                        d.transform.rotate(Quat::from_axis_angle(axis, (deg as f32).to_radians()));
                        d.dirty_transform = true;
                    })
                });
            }
            let c2 = c.clone();
            engine.register_fn("look_at", move |e: &mut ScriptEntity, target: Vec3| -> Result<(), Box<EvalAltResult>> {
                with_entity!(c2, e, |d| {
                    let from = d.world_position();
                    if (target - from).length_squared() > 1e-8 {
                        d.set_world_rotation(Transform::from_translation(from).looking_at(target, Vec3::Y).rotation);
                    }
                })
            });
            let c2 = c.clone();
            engine.register_fn("distance_to", move |e: &mut ScriptEntity, o: ScriptEntity| -> Result<f64, Box<EvalAltResult>> {
                let g = lock(&c2);
                let a = g.entities.get(&e.id).ok_or_else(|| err("entity no longer exists"))?;
                let b = g.entities.get(&o.id).ok_or_else(|| err("other entity no longer exists"))?;
                Ok(a.world_position().distance(b.world_position()) as f64)
            });
            // Hierarchy: parent / children / child("Name" or "A/B").
            let c2 = c.clone();
            engine.register_get("parent", move |e: &mut ScriptEntity| -> Result<Dynamic, Box<EvalAltResult>> {
                let g = lock(&c2);
                let d = g.entities.get(&e.id).ok_or_else(|| err(format!("entity {} no longer exists", e.id)))?;
                Ok(d.parent
                    .filter(|p| g.entities.contains_key(p))
                    .map_or(Dynamic::UNIT, |id| Dynamic::from(ScriptEntity { id })))
            });
            // Set: the snapshot changes at once (parent / children read it this
            // frame); the world after the scripts ran, after this frame's spawns.
            fn reparent(g: &mut Ctx, child: u64, parent: Option<u64>) -> Result<(), Box<EvalAltResult>> {
                if !g.entities.contains_key(&child) {
                    return Err(err(format!("entity {child} no longer exists")));
                }
                if let Some(p) = parent {
                    let mut cur = Some(p);
                    while let Some(a) = cur {
                        if a == child {
                            return Err(err("an object can't be put under itself or one of its children"));
                        }
                        cur = g.entities.get(&a).and_then(|d| d.parent);
                    }
                    if !g.entities.contains_key(&p) {
                        return Err(err(format!("parent entity {p} no longer exists")));
                    }
                }
                let old = g.entities.get(&child).and_then(|d| d.parent);
                if let Some(o) = old.and_then(|o| g.entities.get_mut(&o)) {
                    o.children.retain(|c| *c != child);
                }
                if let Some(n) = parent.and_then(|p| g.entities.get_mut(&p)) {
                    n.children.push(child);
                }
                if let Some(d) = g.entities.get_mut(&child) {
                    d.parent = parent;
                }
                g.reparents.push((child, parent));
                Ok(())
            }
            let c2 = c.clone();
            engine.register_set("parent", move |e: &mut ScriptEntity, p: ScriptEntity| reparent(&mut lock(&c2), e.id, Some(p.id)));
            let c2 = c.clone();
            engine.register_set("parent", move |e: &mut ScriptEntity, _: ()| reparent(&mut lock(&c2), e.id, None));
            let c2 = c.clone();
            engine.register_get("children", move |e: &mut ScriptEntity| -> Result<rhai::Array, Box<EvalAltResult>> {
                let g = lock(&c2);
                let d = g.entities.get(&e.id).ok_or_else(|| err(format!("entity {} no longer exists", e.id)))?;
                Ok(d.children
                    .iter()
                    .filter(|c| g.entities.contains_key(*c))
                    .map(|&id| Dynamic::from(ScriptEntity { id }))
                    .collect())
            });
            let c2 = c.clone();
            engine.register_fn("child", move |e: &mut ScriptEntity, path: &str| -> Result<Dynamic, Box<EvalAltResult>> {
                let g = lock(&c2);
                if !g.entities.contains_key(&e.id) {
                    return Err(err(format!("entity {} no longer exists", e.id)));
                }
                Ok(runner::find_below(&g.entities, e.id, path).map_or(Dynamic::UNIT, |id| Dynamic::from(ScriptEntity { id })))
            });
            let c2 = c.clone();
            engine.register_fn("destroy", move |e: &mut ScriptEntity| {
                let mut g = lock(&c2);
                if !g.destroy.contains(&e.id) {
                    g.destroy.push(e.id);
                }
            });
            // Custom variables: `this.speed = 3` / `this.speed`.
            let c2 = c.clone();
            engine.register_indexer_get(move |e: &mut ScriptEntity, key: &str| -> Dynamic {
                lock(&c2).vars.get(&e.id).and_then(|m| m.get(key).cloned()).unwrap_or(Dynamic::UNIT)
            });
            let c2 = c.clone();
            engine.register_indexer_set(move |e: &mut ScriptEntity, key: &str, value: Dynamic| {
                lock(&c2).vars.entry(e.id).or_default().insert(key.into(), value);
            });
            let c2 = c.clone();
            engine.register_fn("has", move |e: &mut ScriptEntity, key: &str| {
                lock(&c2).vars.get(&e.id).is_some_and(|m| m.contains_key(key))
            });

            // Any reflected component: get / set / add / remove / has_component.
            let c2 = c.clone();
            engine.register_fn("get", move |e: &mut ScriptEntity, name: &str| -> Result<Dynamic, Box<EvalAltResult>> {
                let g = lock(&c2);
                let world = g.world.ok_or_else(|| err("get() only works while scripts run"))?;
                // SAFETY: see components::WorldPtr.
                let world = unsafe { &*world.0 };
                let entity = Entity::try_from_bits(e.id).ok_or_else(|| err("get(): entity spawned this frame; try next frame"))?;
                let Some((type_path, mut value)) = components::read_component(world, entity, name).map_err(err)? else {
                    return Ok(Dynamic::UNIT);
                };
                let info = components::type_info(world, &type_path);
                for (id, op, _) in &g.component_ops {
                    if let (true, components::ComponentOp::Set { type_path: t, patch }, Some(info)) = (*id == e.id, op, info)
                        && *t == type_path
                    {
                        components::merge(&mut value, patch, info);
                    }
                }
                Ok(components::json_to_dynamic(&value))
            });
            let c2 = c.clone();
            engine.register_fn("set", move |cx: NativeCallContext, e: &mut ScriptEntity, name: &str, value: Dynamic| -> Result<(), Box<EvalAltResult>> {
                let mut g = lock(&c2);
                let world = g.world.ok_or_else(|| err("set() only works while scripts run"))?;
                // SAFETY: see components::WorldPtr.
                let type_path = components::type_path_of(unsafe { &*world.0 }, name).map_err(err)?;
                let patch = components::dynamic_to_json(&value).map_err(err)?;
                let at = components::origin(&g.current_script, cx.call_position());
                g.component_ops.push((e.id, components::ComponentOp::Set { type_path, patch }, at));
                Ok(())
            });
            let c2 = c.clone();
            engine.register_fn("add", move |cx: NativeCallContext, e: &mut ScriptEntity, name: &str| -> Result<(), Box<EvalAltResult>> {
                let mut g = lock(&c2);
                let world = g.world.ok_or_else(|| err("add() only works while scripts run"))?;
                // SAFETY: see components::WorldPtr.
                let type_path = components::type_path_of(unsafe { &*world.0 }, name).map_err(err)?;
                let at = components::origin(&g.current_script, cx.call_position());
                g.component_ops.push((e.id, components::ComponentOp::Add { type_path }, at));
                Ok(())
            });
            let c2 = c.clone();
            engine.register_fn("remove", move |cx: NativeCallContext, e: &mut ScriptEntity, name: &str| -> Result<(), Box<EvalAltResult>> {
                let mut g = lock(&c2);
                let world = g.world.ok_or_else(|| err("remove() only works while scripts run"))?;
                // SAFETY: see components::WorldPtr.
                let type_path = components::type_path_of(unsafe { &*world.0 }, name).map_err(err)?;
                let at = components::origin(&g.current_script, cx.call_position());
                g.component_ops.push((e.id, components::ComponentOp::Remove { type_path }, at));
                Ok(())
            });
            let c2 = c.clone();
            engine.register_fn("has_component", move |e: &mut ScriptEntity, name: &str| -> Result<bool, Box<EvalAltResult>> {
                let g = lock(&c2);
                let world = g.world.ok_or_else(|| err("has_component() only works while scripts run"))?;
                let Some(entity) = Entity::try_from_bits(e.id) else { return Ok(false) };
                // SAFETY: see components::WorldPtr.
                Ok(components::read_component(unsafe { &*world.0 }, entity, name).map_err(err)?.is_some())
            });

            // Messages between scripts: delivered next frame to `fn on_message(name, data, sender)`.
            let c2 = c.clone();
            engine.register_fn("send", move |target: ScriptEntity, name: &str, data: Dynamic| {
                let mut g = lock(&c2);
                let sender = g.current_entity;
                g.messages.push((target.id, name.to_string(), data, sender));
            });
            let c2 = c.clone();
            engine.register_fn("send", move |target: &str, name: &str, data: Dynamic| {
                let mut g = lock(&c2);
                let sender = g.current_entity;
                let ids: Vec<u64> = g.entities.iter().filter(|(_, d)| d.name == target).map(|(id, _)| *id).collect();
                for id in ids {
                    g.messages.push((id, name.to_string(), data.clone(), sender));
                }
            });
            let c2 = c.clone();
            engine.register_fn("broadcast", move |name: &str, data: Dynamic| {
                let mut g = lock(&c2);
                let sender = g.current_entity;
                // u64::MAX = every scripted entity.
                g.messages.push((u64::MAX, name.to_string(), data, sender));
            });

            // Globals: find / spawn / destroy.
            let c2 = c.clone();
            engine.register_fn("find", move |name: &str| -> Dynamic {
                let g = lock(&c2);
                // The shallowest match that is not an instance wrapper: the
                // prefab's own root, not a same-named node inside its model.
                let depth = |mut id: u64| {
                    let mut n = 0u32;
                    while let Some(p) = g.entities.get(&id).and_then(|d| d.parent) {
                        id = p;
                        n += 1;
                    }
                    n
                };
                let found = g.entities.iter().filter(|(_, d)| d.name == name).min_by_key(|(id, d)| (d.instance_wrapper, depth(**id), **id));
                match found.map(|(id, _)| *id) {
                    Some(id) => Dynamic::from(ScriptEntity { id }),
                    None => Dynamic::UNIT,
                }
            });
            let c2 = c.clone();
            engine.register_fn("find_with_tag", move |tag: &str| -> rhai::Array {
                let g = lock(&c2);
                let mut ids: Vec<u64> =
                    g.entities.iter().filter(|(_, d)| d.tag == tag && !d.instance_wrapper).map(|(id, _)| *id).collect();
                ids.sort();
                ids.into_iter().map(|id| Dynamic::from(ScriptEntity { id })).collect()
            });
            let c2 = c.clone();
            engine.register_fn("find_all", move |prefix: &str| -> rhai::Array {
                let g = lock(&c2);
                let mut ids: Vec<u64> =
                    g.entities.iter().filter(|(_, d)| d.name.starts_with(prefix) && !d.instance_wrapper).map(|(id, _)| *id).collect();
                ids.sort();
                ids.into_iter().map(|id| Dynamic::from(ScriptEntity { id })).collect()
            });
            // Terrain: the ground under a point (editor_runtime::terrain).
            let c2 = c.clone();
            engine.register_fn("terrain_height", move |x: f64, z: f64| terrain_height_of(&c2, x, z));
            let c2 = c.clone();
            engine.register_fn("terrain_height", move |x: i64, z: i64| terrain_height_of(&c2, x as f64, z as f64));
            let c2 = c.clone();
            engine.register_fn("terrain_height", move |p: Vec3| terrain_height_of(&c2, p.x as f64, p.z as f64));
            let c2 = c.clone();
            engine.register_fn("terrain_normal", move |x: f64, z: f64| match terrain_sample(&c2, x, z) {
                Some(s) => Dynamic::from(s.normal),
                None => Dynamic::UNIT,
            });
            let c2 = c.clone();
            let spawn = move |kind: &str, pos: Vec3| -> ScriptEntity {
                let mut g = lock(&c2);
                let id = g.next_pending;
                g.next_pending += 1;
                // A prefab is named after its file until the next frame shows its root's own name.
                let name = match kind.strip_suffix(".scn.ron") {
                    Some(stem) => stem.rsplit('/').next().unwrap_or(stem).to_string(),
                    None => kind.to_string(),
                };
                g.entities.insert(
                    id,
                    EntityData {
                        name,
                        transform: Transform::from_translation(pos),
                        color: None,
                        visible: true,
                        dirty_transform: true,
                        ..default()
                    },
                );
                g.spawns.push(SpawnRequest { pending_id: id, kind: kind.to_string(), pool: None });
                ScriptEntity { id }
            };
            let s2 = spawn.clone();
            // `spawn` is a reserved keyword in Rhai, so scripts could never call it by that name.
            engine.register_fn("instantiate", move |kind: &str, pos: Vec3| s2(kind, pos));
            engine.register_fn("instantiate", move |kind: &str| spawn(kind, Vec3::ZERO));
            let c2 = c.clone();
            engine.register_fn("destroy", move |e: ScriptEntity| {
                let mut g = lock(&c2);
                if !g.destroy.contains(&e.id) {
                    g.destroy.push(e.id);
                }
            });
        }

        // ---- events for other plugins ------------------------------------
        {
            let c = ctx.clone();
            let emit = move |name: &str, data: Dynamic| {
                let value = components::event_json(&data);
                let mut g = lock(&c);
                let sender = g.current_entity;
                g.events.push((sender, name.to_string(), value));
            };
            let e2 = emit.clone();
            engine.register_fn("emit", move |name: &str| e2(name, Dynamic::UNIT));
            let e2 = emit.clone();
            engine.register_fn("emit", move |name: &str, data: Dynamic| e2(name, data));
            let e2 = emit.clone();
            engine.register_fn("play_sound", move |path: &str| e2("play_sound", Dynamic::from(path.to_string())));
            let e2 = emit.clone();
            // The target is an object's name or an entity (`this`, `find(..)`).
            let hud = move |event: &str, target: Dynamic, key: &str, value: Dynamic| {
                let mut m = Map::new();
                m.insert("target".into(), target);
                m.insert(key.into(), value);
                e2(event, Dynamic::from_map(m))
            };
            let h = hud.clone();
            engine.register_fn("set_text", move |target: &str, text: Dynamic| {
                h("set_text", Dynamic::from(target.to_string()), "text", Dynamic::from(text.to_string()))
            });
            let h = hud.clone();
            engine.register_fn("set_text", move |target: ScriptEntity, text: Dynamic| {
                h("set_text", Dynamic::from(target), "text", Dynamic::from(text.to_string()))
            });
            let h = hud.clone();
            engine.register_fn("set_bar", move |target: &str, value: f64| {
                h("set_bar", Dynamic::from(target.to_string()), "value", Dynamic::from(value))
            });
            let h = hud.clone();
            engine.register_fn("set_bar", move |target: ScriptEntity, value: f64| {
                h("set_bar", Dynamic::from(target), "value", Dynamic::from(value))
            });

            // Floating text, the hit marker, camera shake and the camera rig
            // (editor_gameplay handles the events). Points go as [x, y, z].
            let point = |v: Vec3| Dynamic::from_array(vec![Dynamic::from(v.x as f64), Dynamic::from(v.y as f64), Dynamic::from(v.z as f64)]);
            let e2 = emit.clone();
            let floating = move |position: Vec3, text: Dynamic, options: Map| {
                let mut m = Map::new();
                for (k, v) in options {
                    let v = if v.is::<Vec3>() { point(v.cast::<Vec3>()) } else { v };
                    m.insert(k, v);
                }
                m.insert("position".into(), point(position));
                m.insert("text".into(), Dynamic::from(text.to_string()));
                e2("floating_text", Dynamic::from_map(m))
            };
            let f = floating.clone();
            engine.register_fn("floating_text", move |position: Vec3, text: Dynamic| f(position, text, Map::new()));
            engine.register_fn("floating_text", move |position: Vec3, text: Dynamic, options: Map| floating(position, text, options));
            let e2 = emit.clone();
            engine.register_fn("hit_marker", move || e2("hit_marker", Dynamic::UNIT));
            let e2 = emit.clone();
            engine.register_fn("hit_marker", move |target: &str| e2("hit_marker", Dynamic::from(target.to_string())));
            let e2 = emit.clone();
            engine.register_fn("hit_marker", move |target: ScriptEntity| e2("hit_marker", Dynamic::from(target)));
            let e2 = emit.clone();
            let impulse = move |strength: f64, duration: f64, position: Option<Vec3>| {
                let mut m = Map::new();
                m.insert("strength".into(), Dynamic::from(strength));
                m.insert("duration".into(), Dynamic::from(duration));
                if let Some(p) = position {
                    m.insert("position".into(), point(p));
                }
                e2("camera_impulse", Dynamic::from_map(m))
            };
            let i2 = impulse.clone();
            engine.register_fn("camera_impulse", move |strength: f64, duration: f64| i2(strength, duration, None));
            engine.register_fn("camera_impulse", move |strength: f64, duration: f64, position: Vec3| impulse(strength, duration, Some(position)));
            let e2 = emit.clone();
            engine.register_fn("generate_impulse", move |source: &str| e2("generate_impulse", Dynamic::from(source.to_string())));
            let e2 = emit.clone();
            engine.register_fn("generate_impulse", move |source: ScriptEntity| e2("generate_impulse", Dynamic::from(source)));
            let e2 = emit.clone();
            engine.register_fn("camera_aim", move |on: bool| {
                let mut m = Map::new();
                m.insert("on".into(), Dynamic::from(on));
                e2("camera_aim", Dynamic::from_map(m))
            });
            for name in ["camera_look", "camera_face"] {
                let e2 = emit.clone();
                engine.register_fn(name, move |direction: Vec3| {
                    let mut m = Map::new();
                    m.insert("direction".into(), point(direction));
                    e2(name, Dynamic::from_map(m))
                });
            }
            let e2 = emit.clone();
            engine.register_fn("camera_reset", move || e2("camera_reset", Dynamic::UNIT));
            // Reflection probes (editor_gameplay::lighting handles the event).
            let e2 = emit.clone();
            engine.register_fn("probe_render", move |probe: &str| e2("probe_render", Dynamic::from(probe.to_string())));
            let e2 = emit.clone();
            engine.register_fn("probe_render", move |probe: ScriptEntity| e2("probe_render", Dynamic::from(probe)));
        }

        // ---- scenes ------------------------------------------------------
        {
            let c = ctx.clone();
            engine.register_fn("load_scene", move |path: &str| lock(&c).scene_request = Some(path.to_string()));
            let c = ctx.clone();
            engine.register_fn("load_scene", move |index: i64| -> Result<(), Box<EvalAltResult>> {
                let mut g = lock(&c);
                let Some(path) = usize::try_from(index).ok().and_then(|i| g.scenes_in_build.get(i)).cloned() else {
                    return Err(format!(
                        "load_scene({index}): File > Build Settings has {} scene(s): {}",
                        g.scenes_in_build.len(),
                        g.scenes_in_build.iter().enumerate().map(|(i, s)| format!("{i} {s}")).collect::<Vec<_>>().join(", ")
                    )
                    .into());
                };
                g.scene_request = Some(path);
                Ok(())
            });
            let c = ctx.clone();
            engine.register_fn("scene_count", move || lock(&c).scenes_in_build.len() as i64);
            let c = ctx.clone();
            engine.register_fn("scene_index", move || {
                let g = lock(&c);
                g.scenes_in_build.iter().position(|s| *s == g.current_scene).map_or(-1, |i| i as i64)
            });
            let c = ctx.clone();
            engine.register_fn("reload_scene", move || {
                let mut g = lock(&c);
                g.scene_request = Some(g.current_scene.clone());
            });
            let c = ctx.clone();
            engine.register_fn("current_scene", move || lock(&c).current_scene.clone());
            let c = ctx.clone();
            engine.register_fn("quit", move || lock(&c).quit = true);
        }

        player::register(&mut engine, ctx);
        animator::register(&mut engine, ctx);
        spline::register(&mut engine, ctx);
        nav::register(&mut engine, ctx);
        effects::register(&mut engine, ctx);
        crate::promesh::register(&mut engine, ctx);
        crate::particles::register(&mut engine, ctx);
        crate::ik::register(&mut engine, ctx);
        crate::mixer::register(&mut engine, ctx);
        #[cfg(feature = "physics")]
        physics::register(&mut engine, ctx);

        engine
    }
}

/// `after` / `every`: queue a call of this script's function `f`.
fn add_timer(ctx: &Shared, seconds: f64, f: &str, repeat: bool) {
    let mut g = lock(ctx);
    let (id, now) = (g.current_entity, g.play_time);
    let seconds = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
    // A repeating timer needs a step, or it would never move past `now`.
    let every = repeat.then_some(seconds.max(0.001));
    g.timers.entry(id).or_default().push(ScriptTimer { function: f.to_string(), due: now + seconds, every });
}

/// An input action and the index of a direction named "up", "down", "left",
/// "right" (an Axis's "negative" / "positive"), or an error.
fn action_direction<'a>(g: &'a Ctx, name: &str, dir: &str) -> Result<(&'a editor_runtime::input_actions::ActionState, usize), Box<EvalAltResult>> {
    let d = editor_runtime::input_actions::InputDirection::parse(dir)
        .ok_or_else(|| err(format!("'{dir}' is not a direction: use \"up\", \"down\", \"left\", \"right\" (an Axis: \"negative\", \"positive\")")))?;
    Ok((action(g, name)?, d.index()))
}

/// An input action by name, or an error naming the project's actions.
fn action<'a>(g: &'a Ctx, name: &str) -> Result<&'a editor_runtime::input_actions::ActionState, Box<EvalAltResult>> {
    g.actions.iter().find(|a| a.name == name).ok_or_else(|| {
        let names: Vec<&str> = g.actions.iter().map(|a| a.name.as_str()).collect();
        let has = if names.is_empty() { "no actions".to_string() } else { names.join(", ") };
        err(format!("no input action named '{name}'; Project Settings > Input has: {has}"))
    })
}
