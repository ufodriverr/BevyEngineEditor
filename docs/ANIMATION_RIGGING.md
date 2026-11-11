# Animation Rigging (IK)

IK constraints adjust a model's animated pose every frame, like Unity's
Animation Rigging package: a hand reaches for a cup, the head follows the
player, the feet stand on the stairs, a robot arm reaches a part. They work
on any model with a skeleton (glTF / GLB, FBX imported by the editor), on the
animation the model plays (`ModelAnimation`, `Animator`) or on its rest pose.

| Component | Unity's | What it does |
|-----------|---------|--------------|
| `TwoBoneIk` | Two Bone IK Constraint | A limb (upper arm, elbow, hand; thigh, knee, foot) reaches a target; the middle joint bends towards a hint |
| `ChainIk` | Chain IK Constraint | Every bone from a root to a tip turns so the tip reaches a target (FABRIK or CCD), with joint limits |
| `LookAtIk` | Multi-Aim Constraint | One bone, or spine-neck-head sharing the turn, faces a target, within angle limits |
| `FootPlacement` | (foot IK) | Feet stand on the colliders under them, tilted to the slope; the pelvis lowers so the lower foot reaches |

All four are in **Add Component ▸ Animation Rigging**. The code is
`crates/runtime/src/ik/` (`editor_runtime::ik`): the components, the solvers
(`ik/solve.rs`, plain math with unit tests) and the bone paths
(`ik/bones.rs`); the ground rays are `crates/physics/src/ik_ground.rs`.

## Setting one up

1. Select the model object (the one with the `GltfModel`) and add the
   constraint. For a second constraint of the same kind (left and right
   hand), add an empty object under the model and put it there: a
   constraint works on the model it is on or under, like Unity's rig objects.
2. Pick the bones. Bone fields are dropdowns of the model's skeleton with a
   search; the field shows the bone's name, its full path on hover, and a
   bone the model lacks in red. The **Auto** buttons fill the rest:
   - Two Bone IK: pick the **tip** (the hand or foot), press **Auto from
     tip**: mid and root become its parent and grandparent. Left empty they
     mean the same.
   - Chain IK: pick the **tip**, set the number of bones, press **Auto root**.
   - Look At: press **Auto from head**: the head (a bone named like Head, or
     the last one listed) and the two bones above it, with shares 0.3, 0.5
     and 1.
   - Foot Placement: press **Detect legs**: one leg per bone named like a
     foot, paw or hoof (a wolf's back legs take the bone above the paw), the
     knee and thigh above each, the pelvis their common parent.
3. Give it a target: any scene object, by name (drag it from the Hierarchy
   onto the field), or **Create target**, which makes an "IK Target" at the
   tip and sets it (also GameObject ▸ Animation Rigging ▸ IK Target with the
   constraint selected).
4. Drag the target in the Scene view: the IK runs while editing too.

The card's first line says what is missing ("tip: the model has no bone
'Hand'", "the model has not loaded yet") or, when it is set up, its bones,
its target and how far the tip ended from it.

While the model, a constraint object or a target is selected, the Scene view
draws the chains (blue), the targets (yellow crosses), the hints (magenta),
a look-at's aim line, and for feet the rays (grey), where they hit (green
when the foot is planted) and the pelvis (orange).

## Bones and targets

A bone is named by its path inside the model, the way prefab overrides name a
model's parts: `"Armature/Hips/Spine/Neck/Head"` (below the model's hidden
scene root; a `/` in a name is `_`, a repeated name gets `#1`). Paths are
resolved to entities when the constraint is added or changed, when it moves
to another parent and when the model spawns (`WorldInstanceReady`: scene
load, reimport, Play and Stop), never by searching every frame, so they
survive the model respawning. A bone renamed in the scene (an override)
still resolves by its name in the file.

Targets and hints are scene objects named by their `Name`, like a joint's
connected body. A target that appears later (spawned, renamed) is picked up
when it gets its name.

## The constraints

### Two Bone IK

| Field | |
|-------|--|
| `weight` | 0 = off (the animation as it is), 1 = the tip on the target |
| `tip`, `mid`, `root` | The bones; mid and root default to the tip's parent and grandparent |
| `target` | The object the tip reaches for |
| `hint`, `hint_weight` | The object the middle joint bends towards (empty: it keeps the animation's bend) |
| `maintain_target_rotation`, `rotation_weight` | The tip also takes the target's rotation |

The bone lengths stay; a target out of reach gets a straight limb pointing
at it.

### Chain IK

| Field | |
|-------|--|
| `weight` | 0 = off, 1 = the tip on the target |
| `root`, `tip` | The first bone that turns and the end of the chain |
| `target` | The object the tip reaches for |
| `solver` | `Fabrik` (smooth, natural for tails and tentacles) or `Ccd` (joint by joint from the tip) |
| `iterations`, `tolerance` | Most passes per frame; close enough, in world units |
| `maintain_target_rotation` | The tip also takes the target's rotation |
| `limit` | Every joint's limit: `Free`, `Cone { max_angle }` or `Hinge { axis, min, max }` (degrees) |
| `limits` | Single joints' own limits (a robot: one hinge per joint) |

Limits are measured from the pose the animation (or the rest pose) gives
the joint, carried along by its parent: a cone keeps the bone within
`max_angle` of that direction; a hinge lets it turn only about `axis` (in
the bone's own space) between `min` and `max`.

### Look At

| Field | |
|-------|--|
| `weight` | 0 = off, 1 = fully facing the target |
| `bones` | Root first (spine, neck, head), each below the one before: `bone`, `weight` (its share of the turn still needed; the last usually 1), `max_angle` (the most it turns, degrees) |
| `target` | The object to face |
| `aim_axis` | The last bone's axis that points at the target, in its own space |
| `keep_upright`, `up_axis` | Keep that axis of the last bone towards the world up, so the head does not roll |

Bone axes differ between rigs. Put the target where the head looks in the
animation and press **Aim axis from target**: it measures `aim_axis` and
`up_axis`.

### Foot Placement

| Field | |
|-------|--|
| `weight` | 0 = off, 1 = full planting |
| `legs` | Per leg `foot`, `knee`, `thigh` (knee and thigh empty = the foot's parent and grandparent) |
| `pelvis`, `move_pelvis` | The bone every leg hangs from (empty = their common parent), lowered when a foot's ground is lower |
| `foot_height_offset` | Raise planted feet by this much |
| `max_step_up`, `max_step_down` | How far above / below the character's ground a foot reaches |
| `layers` | Collision layers the feet stand on (empty = every layer but Ignore Raycast) |
| `align_to_ground`, `max_foot_angle` | Tilt planted feet to the slope, at most this many degrees |
| `foot_speed`, `pelvis_speed` | How fast feet and pelvis follow height changes (per second; 0 = at once) |

Each frame, for every leg: a ray goes straight down from `max_step_up` above
the character's ground (the model object's height) at the animated foot, as
far as `max_step_down` below it. The ground's height relative to the
character's moves the foot up or down from where the animation put it (a
foot lifted mid-step stays lifted), the foot tilts to the ground's normal,
and two-bone IK bends the leg. The pelvis lowers by the lowest planted
foot's drop (never up: a foot on a step bends its knee), smoothed. Works for
two legs (the goblin: `LeftFoot`, `RightFoot`) and four (the wolf:
`FrontPaw_L/R`, `BackFoot_L/R`).

The rays hit the colliders while playing (the way scripts' `raycast` does:
solid colliders on the wanted layers, triggers ignored) and, while editing
(colliders are built when Play starts), the meshes of the objects that have
a `Collider3d`. The character's own colliders (the model, the objects above
it such as a character controller, the objects below it) are never ground.
Put the `FootPlacement` on the model whose origin is at its feet.

## With root motion and layers

IK works the same on an Animator with **Apply Root Motion** (docs:
[COMPONENTS.md, Root motion](COMPONENTS.md#root-motion)): the root bone's
motion moves the object before propagation, so targets, foot rays and the
pelvis are measured from where the object is now; a Foot Placement on a
model whose walk is in place keeps planting its feet as the object moves.
Additive layers add their clips' change from the first frame (not raw
values; rotations about each bone's own axes, as Unity does, made after
Bevy posed the bones and before the IK), so an aim or lean layer under a
Look At keeps the base pose's bones where the IK expects them.

## When it runs

`PostUpdate`, in `editor_runtime::ik::IkSystems` (Resolve, Prepare, Probe,
Solve): after Bevy's animation has posed the bones (`AnimationSystems`, which
plays `ModelAnimation`, the `Animator` and their editor previews; both only
set up their players in `Update`) and before transform propagation, so the
rendered skin, picking and everything reading `GlobalTransform` see the
result. Order inside Solve: foot placement (it moves the pelvis), two-bone,
chain, look-at.

The animated pose stays the source: every local `Transform` the IK writes is
put back right after propagation, so the next frame starts from the
animation (or the rest pose) again. A weight below 1 never creeps towards 1,
weight 0 is the animation untouched, and nothing the IK did ends up in the
scene file or the model's overrides. `GlobalTransform` keeps the IK pose.

## Scripts

```rhai
ik_weight("LookAt", 0.5);                    // a kind, or a constraint object's name
this.ik_target("LeftHand", find("Cup"));
find("Robot").ik_weight("ChainIK", 0.0);
```

See [SCRIPTING.md](SCRIPTING.md#ik-animation-rigging).

## API

- `editor.ik_add {entity, kind, tip | bones | feet, target?, create_target?, name?, ...}`
  adds a constraint set up from its bones (two_bone: mid and root from the
  tip's parents; chain: `length` bones up; look_at: spine, neck and head;
  foot_placement: legs detected by name). It answers "still loading" until
  the model has spawned.
- `editor.ik_info {entity}`: each constraint's resolved bones and their
  positions, its target, `reach_error` (tip to target now), a look-at's
  `aim_error_degrees`, a foot placement's legs (planted, ground point and
  normal) and pelvis offset.

```json
{"method": "editor.ik_add", "params": {"entity": "Fox", "kind": "chain", "tip": "b_LeftFoot02_018", "length": 3, "create_target": true}}
{"method": "editor.ik_info", "params": {"entity": "Fox"}}
```

# Property clips and the Animation window

Unity's Animation window: make clips that animate **any field** of an
object and its children (a door's rotation, a platform's position, a
light's intensity, a UI image's colour, a material parameter) without code.
Clips made this way are files, `*.anim.ron` ("property clips"; a model's
clips are the ones `ModelAnimation` and the Animator play from the model).

## The clip file

```ron
(
    name: "door_open",
    length: 1.5,              // seconds
    frame_rate: 60.0,         // Unity's Samples: keys snap to frames
    wrap_mode: ClampForever,  // Once, Loop, PingPong, ClampForever
    tracks: [
        (component: "Transform", field: "rotation.y",
         keys: [(time: 0.0, value: 0.0), (time: 1.5, value: 95.0)]),
        (path: "Door Panel", component: "MaterialSpec", field: "emissive_strength",
         keys: [(time: 0.0, value: 0.0), (time: 0.75, value: 4.0, mode: Linear), (time: 1.5, value: 0.0)]),
    ],
    events: [(time: 1.5, function: "DoorOpened")],
)
```

A **track** is one number: `path` (the object, by names below the animated
root, like Unity's paths; empty = the root itself, `"Lamp/Bulb"` a
grandchild; the first child of a name), `component` (its short type name or
full type path) and `field` (a reflect path in the component down to the
number). What a field can be:

| Field | Channels | Example |
|-------|----------|---------|
| A number (`f32`, `f64`, whole numbers) | itself | `PointLight.intensity`, `ShaderMaterial.params.x`... |
| A vector (`Vec2`, `Vec3`, `Vec4`) | `.x .y .z .w`, one track each | `Transform.translation.y`, `Transform.scale.x` |
| A rotation (`Quat`) | `.x .y .z`: **Euler angles in degrees**, like Unity's Inspector (Y, then X, then Z) | `Transform.rotation.y` |
| A colour (`Color`) | `.r .g .b .a` (sRGB 0..1) | `PointLight.color.r`, `UiImage.color.a` |
| A bool, a plain enum | itself, **stepped** (0 / 1, the variant's index) | `PointLight.shadow_maps_enabled`, `Visibility` (field `""`) |

Keys have a time (seconds), a value, in / out tangents (slopes, value per
second) and a tangent mode: `Auto` (Unity's Clamped Auto: smooth, flat at
the ends and at peaks, worked out again whenever keys change; the default,
left out of the file), `Free` (one slope on both sides, set by hand),
`Linear` (straight to the neighbours), `Constant` (holds until the next key)
and `Broken` (in and out set separately). Between two keys the value is a
cubic Hermite curve (Unity's AnimationCurve); before the first key it is the
first key's value, after the last the last's. A hand-written file only needs
times and values. Rotation channels are interpolated as angles (0 to 360 is
a whole turn).

**Events** (Unity's AnimationEvent): at `time` seconds the root's script
gets `fn on_anim_event(function, argument)` (a number or text, `()`
without), once per loop (a Ping Pong clip passes each event on the way there
and back), also when an Animator state plays the clip.

The code: `crates/runtime/src/property_clip/` (`editor_runtime::property_clip`):
`clip.rs` (the file, sampling, the edits), `binding.rs` (tracks resolved to
fields), `player.rs` (the `Animation` component, the writing system).

## Playing them

**`Animation`** (Add Component ▸ Animation ▸ Animation; Unity's legacy
Animation component): `clip` (the default clip, a property clip field),
`clips` (more clips scripts play by name), `play_automatically` (the
default clip starts when the game starts or the object is spawned),
`wrap_mode` (`Default` = each clip's own), `speed`. A `Once` clip shows its
last frame and stops; `ClampForever` holds it and keeps playing. The
read-only `AnimationLive` shows what plays.

**Animator states**: a state's Motion can be a property clip: drop the
`.anim.ron` file on the state's Motion field, pick it from the clip picker
(its own group at the end of the list) or `editor.set_state_motion` with
`clip` = the path. Its length counts for the state's time like a model
clip's, crossfades and blend trees weigh it, and its events fire. An
Animator whose object has **no model** runs too (a door with Open / Closed
states driven by a Bool): its states play property clips. Property clips
played by an Animator write the scene only while the game runs (in edit
mode the Animation window previews them).

**The blending rule** for property tracks: the **highest layer** that
animates a field writes it (a layer's weight below 1 does not mix it with
the layers under it); within one layer the clips playing (a crossfade, a
blend tree) **blend by weight**; stepped values (bools, enums, whole
numbers) take the value of the clip with the largest weight.

**How values are written**: each track is resolved once per root, when a
clip first plays there: the object by its path, the component's
`ReflectComponent`, the field's parsed reflect path and its kind; the
channels of one property share one binding (a rotation is written once from
its three angles). Playing only samples the curves and writes through
those accessors (a value that doesn't change isn't written, so nothing is
marked changed). The bindings are made again only on explicit events: a
clip file loaded or changed, a name or parent changed on the root or below
it, an object they write lost its parent (despawned). A track whose object
or field is missing is said once in the log and skipped. The writing system
runs in `PostUpdate` before transforms propagate and the authoring
components sync (a `MaterialSpec` field animates the material the same
frame), and before IK.

## The Animation window

Window ▸ Animation (Ctrl+6), or double-click an `.anim.ron` file. It shows
the selected object's animated root (itself, or the nearest object above it
with an Animation or Animator) and one of its clips: the clips of its
Animation and the property clips its Animator's states play. An object
without one offers **Create** (a clip in `animations/`, put on an Animation
component added to the object); the clip menu has **Create New Clip...**.

- **Preview**: the clip is sampled on the object while editing (the
  playhead, or **Play**). Every animated property's value is copied when it
  starts and put back exactly when it ends (Preview off, another clip, Play,
  `editor.anim_preview {stop}`): previewing never changes the scene. Undo
  steps, Save and Play are made from the scene without the preview's values,
  which are sampled again afterwards. Moving the playhead turns Preview on.
- **Record** (⏺, red): any change to the object or its children while
  recording (Inspector, gizmo, API: anything that makes an undo step)
  becomes keys at the playhead, one undo step of the clip file: every
  channel of a vector, rotation or colour that changed (rotations as Euler
  angles near the curve), numbers, bools and enums. The changed values go
  back to what they were when the preview ends (they belong to the clip now,
  as in Unity).
- Toolbar: go to start, previous key, previous frame, Play (Space), next
  frame, next key, end; the playhead's frame; the clip; **Samples** (frame
  rate); **Length**; wrap mode; **Add Key** (every track at the playhead);
  **Add Event**; Dopesheet / Curves; the ruler in frames (`seconds:frames`)
  or seconds.
- **Property list**: a row per track with its value at the playhead (edit
  it: a key there), the diamond button (a key at the playhead), right-click:
  Remove Property. **Add Property** lists every animatable field of the
  object's and its children's components; picking one adds a track per
  channel with keys at 0 and at the end holding the current value.
- **Dopesheet**: the ruler (click or drag: the playhead), the events row
  (flags; drag to move, double-click to add, right-click: add / delete; the
  selected event's function, from the root's script or typed, and argument
  are at the bottom of the property list), the summary row (a diamond per
  time any track has a key: click selects them all) and a row of diamonds
  per track. Click / Ctrl-click / drag a box to select, drag to move in time
  (frames), Delete, Ctrl+C / Ctrl+V (at the playhead), double-click a row
  for a key, right-click a key: Delete Key and Both Tangents (Clamped Auto,
  Free Smooth, Linear, Constant, Broken). The wheel zooms time, Alt or the
  middle button pans.
- **Curves**: the selected tracks' curves (click rows in the list; none
  selected: all), channels coloured like Unity's (x / r red, y / g green, z
  / b blue). Drag keys in time and value; a selected key shows its tangent
  handles (drag: Free; with Shift, or on a Broken key, one side only).

Every edit is one undo step of the clip file (a drag is one); objects
playing the clip follow at once.

## Scripts and API

```rhai
anim_clip_play("door_open");          // this object's Animation (name, file name or path; () = the default clip)
find("Door").anim_clip_play();
anim_clip_stop();                     // the values stay where they are
anim_clip_sample(0.5);                // jump the playing clip to 0.5 s (stopped: show the default clip there once)
if anim_clip_is_playing() { .. }
fn on_anim_event(name, arg) { .. }    // the clip's events
```

- `editor.anim_clip_create {path, root?, length?, fps?, wrap_mode?}`: a new clip, on `root`'s Animation.
- `editor.anim_clip_edit {path, ops, entity?}`: `set_key` (the track is made when missing; `value: "current"` reads the object), `add_track`, `remove_key`, `move_key`, `set_tangent`, `remove_track`, `add_event`, `set_event`, `remove_event`, `set_settings`, `add_property`; one undo step.
- `editor.anim_clip_info {path, entity?, time?, open?}`: tracks, keys, events; with `entity` the bindings (bound or why not), the object's clips and its animatable fields; the window's rects when it shows the clip.
- `editor.anim_preview {entity, clip?, time | frame, record?, play?, stop?, open?}`: Preview and Record as in the window.

```json
{"method": "editor.anim_clip_create", "params": {"path": "animations/door_open.anim.ron", "root": "Door Hinge", "length": 1.5}}
{"method": "editor.anim_clip_edit", "params": {"path": "animations/door_open.anim.ron", "entity": "Door Hinge", "ops": [
  {"op": "set_key", "component": "Transform", "field": "rotation.y", "time": 0, "value": 0},
  {"op": "set_key", "component": "Transform", "field": "rotation.y", "time": 1.5, "value": 95},
  {"op": "add_event", "time": 1.5, "function": "DoorOpened"}]}}
{"method": "editor.anim_preview", "params": {"entity": "Door Hinge", "time": 0.75}}
```

The sample: `scenes/animation_demo.scn.ron`: a door (`Door Hinge`, its
Animation plays `animations/door_open.anim.ron`: the hinge turns 95 degrees
and the panel glows; the Rust script `src/door_demo.rs` logs the `DoorOpened` event and
plays it again on Space) and a lamp (`Lamp`, `animations/lamp_pulse.anim.ron`
on Loop: its PointLight intensity and its bulb's emission pulse).
