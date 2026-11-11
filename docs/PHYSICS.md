# Physics (avian3d)

The `editor_physics` crate (`crates/physics`, plugin `PhysicsPlugin`, registered in
`game_plugins`) adds Unity-style rigid-body physics on top of
[avian3d 0.7](https://docs.rs/avian3d/0.7.0). Try it with
`sample_project/assets/scenes/physics_demo.scn.ron`: press ▶ Play and the cubes,
balls and the glTF crate fall, bounce and stack. Space launches the orange ball at
the pyramid, W/A/S/D push it and R resets it (the Rust script `src/launcher.rs`).
Clicking an object in the Game view knocks it away (`src/click_push.rs`
on the camera: the mouse's ray, a ray cast, a push and a flash).

## Components (category "Physics" in Add Component)

Scenes only store these plain-data components. While playing they are turned
into avian components; Stop removes those again. Type paths (for scene files and
the remote API): `editor_physics::RigidBody3d`, `editor_physics::Collider3d`,
`editor_physics::character::CharacterController3d`,
`editor_physics::joints::Joint3d`.

### `RigidBody3d` (Unity's Rigidbody)

| Field | |
|-------|--|
| `kind` | `Dynamic` (gravity, forces, collisions) · `Static` (never moves) · `Kinematic` (moved by velocity / transform, pushes dynamic bodies) |
| `mass` | kg. `0` = computed from the colliders' volume (density 1) |
| `initial_velocity` | Velocity when play starts (world space) |
| `linear_damping`, `angular_damping` | Unity's drag / angular drag |
| `gravity_scale` | `0` floats, `1` normal |
| `lock_position`, `lock_rotation` | Freeze movement / rotation per axis (`lock_rotation: (x: true, y: false, z: true)` keeps a body upright) |
| `ccd` | Continuous (swept) collision detection, for fast small objects |
| `can_sleep` | Let bodies at rest sleep (saves CPU) |
| `interpolation` | Unity's Interpolate: `None` (the Transform jumps to each physics step), `Interpolate` (eased between the last two steps: smooth, one step behind) or `Extrapolate` (predicted from the velocity); avian's `TransformInterpolation` / `TransformExtrapolation`. Old scenes load as `None` |

A body needs a collider, either on the same entity or on child entities (their
shapes are combined, like Unity compound colliders).

**While playing**, the RigidBody3d card in the Inspector adds Unity's
**Info** foldout (read-only, every frame): Speed, Velocity, Angular Velocity,
Inertia Tensor (principal moments) and its rotation, Local and World Center
of Mass, Mass, Sleeping; and an **Apply** foldout: a force vector with a
ForceMode (Force, Acceleration, Impulse, VelocityChange), Relative (the
body's own space), At point (a world point: it also turns the body) and
Apply, a torque with its own mode and Apply Torque, and a **Duration**
(seconds, default 1): Force and Acceleration act that long (0: one physics
step, like one `AddForce` call; At point: one step, avian has no constant
force at a point), Impulse and VelocityChange at once. A held push is one
of avian's constant-force components (`ConstantForce`,
`ConstantLocalForce`, `ConstantLinearAcceleration`, `ConstantTorque`…)
plus a `HeldPushes` timer on the body that counts physics time down after
each step and takes it off when the time is up (and on Stop). The API has
the same: `editor.body_info {entity}` and `editor.physics_apply {entity,
mode, force?, torque?, relative?, at_point?, explosion?, duration?}`
(duration default 1 s).

### Forces (Unity's `Rigidbody.AddForce` and friends)

`editor_physics::push_body(world, entity, &BodyPush)` is the one path for
scripts, the Inspector and the API (`BodyPush` and `ForceMode` live in
`editor_runtime::physics_debug`, so the editor names them without this
crate):

| `BodyPush` | Unity |
|--|--|
| `Force { vector, mode, relative, at_point }` | `AddForce`, `AddRelativeForce` (`relative`), `AddForceAtPosition` (`at_point`, world space) |
| `Torque { vector, mode, relative }` | `AddTorque`, `AddRelativeTorque` |
| `Explosion { force, center, radius, upwards_modifier, mode }` | `AddExplosionForce`, as Unity's docs describe it: it acts at the point of the body's colliders closest to `center` (triggers left out; the center of mass when `center` is inside the body or it has no collider), so a blast off to one side also turns the body; away from `center` with `force × (1 − distance / radius)`, the distance measured to that point (radius 0: the full force anywhere, outside it nothing); for the direction only the center seems `upwards_modifier` lower, which lifts things |
| `Held { vector, torque, mode, relative, seconds }` | The Inspector's Duration: a Force / Acceleration (or torque) held for `seconds` of physics time on avian's constant-force components; an instant mode or 0 s acts as the plain push |

`ForceMode` (`ForceMode::velocity_change` gives the velocity change of each
over a step `dt`): `Force` = `v·dt/m` (avian's `apply_force`), `Acceleration` =
`v·dt` (`apply_linear_acceleration`), `Impulse` = `v/m`
(`apply_linear_impulse`), `VelocityChange` = `v` (an impulse of `m·v`; for
torques the world inertia tensor times `v`). Only Dynamic bodies take them
(an error for Kinematic / Static, which Unity ignores too).
`set_sleeping(world, entity, sleep)` is `Sleep` / `WakeUp` (avian's
`SleepBody` / `WakeBody`), and the `KinematicMove` component is
`MovePosition` / `MoveRotation` for the next physics step: one explicit
stage enum (`Requested` → `Stepping`), a kinematic body gets the velocity
that takes it there in that step (so it pushes what is in the way) and loses
it after the step; a dynamic body is put there. The component goes when done.

### `Collider3d` (Unity's Collider + physic material)

| Field | |
|-------|--|
| `shape` | `"Auto"` (default), `{"Box": {"size": [x, y, z]}}`, `{"Sphere": {"radius": r}}`, `{"Capsule": {"radius": r, "length": l}}`, `{"Cylinder": {"radius": r, "height": h}}`, `"ConvexFromMesh"`, `"TrimeshFromMesh"` |
| `offset` | Shape center relative to the entity |
| `sensor` | Trigger: reports overlaps (`TriggerEnter` in Rust, `on_trigger` in scripts) but doesn't collide |
| `friction` | 0 = ice, 0.5 default, 1+ = rubber |
| `restitution` | Bounciness, 0 – 1 |
| `layer` | Its collision layer by name (a list of the project's layers in the Inspector); default `"Default"` |
| `material` | A physics material file (`*.physics.ron`); when set it replaces `friction` and `restitution` |

`Auto` picks the shape from the entity's `MeshPrimitive`: Cube → box, Sphere →
sphere, Plane → 0.1-thick box whose top is the plane, Cylinder, Capsule and Cone
→ the same shape, Torus → its mesh. On a `GltfModel` it uses the model's meshes:
a triangle mesh for static colliders, a convex hull for dynamic bodies; the
same for a ProBuilder mesh (`ProMesh`, see [MODELING.md](MODELING.md)), built
from its polygons.
`ConvexFromMesh` / `TrimeshFromMesh` work on primitives, ProBuilder meshes and glTF models;
for models, the collider is built from all meshes of the model once it has
loaded. Use triangle meshes only for static level geometry.

**2D (sprites).** On a `SpriteRenderer`, `Auto` is a box of the sprite's drawn
rectangle (its size, sheet frame and anchor). 2D runs on the same 3D engine:
the box is 1000 units deep (`shapes::SPRITE_DEPTH`), so sprites drawn at
different z (layers within ±500) still touch, with density 1 / depth so a
sprite's mass is its area. A `RigidBody3d` on a sprite moves only in its plane
and turns only about z (z movement and x / y rotation are locked). The
collider gizmo draws the sprite's rectangle.

A `Collider3d` without a `RigidBody3d` on itself or an ancestor is a **static
collider** (the ground, walls). The entity's Transform scale scales the collider.

### `CharacterController3d` (Unity's CharacterController)

A kinematic capsule (bottom at the entity's origin) that walks, slides along
walls, climbs slopes up to `max_slope_degrees`, falls with `gravity` and jumps
with `jump_speed`, using avian's move-and-slide. With `keyboard` on, the
project's Move and Jump input actions drive it (WASD / arrows / left stick,
Space / the gamepad's South button; Project Settings ▸ Input); scripts can drive it with `this.move(dir)`
and `this.jump()` and read `this.grounded`. It brings its own collider, so
don't add `Collider3d` / `RigidBody3d` to the same entity. Movement is in world
space (WASD = world -Z / +X…) also when the controller is a child, e.g. the
root of a prefab inside its instance: it casts from its world position and
writes back the local one.

`relative_to` names an object (usually the camera): the Move action then
walks where that object looks, flattened onto the ground (W = away from the
camera, A / D = strafe), like Unity's Starter Assets. Empty = world axes. A
name that matches nothing warns once and uses the world axes. It applies to
the built-in input only; a script's `this.move(dir)` is always a world
direction. With `face_movement` it turns toward where it walks: `turning`
is `Instant` (the default, as before) or `Smooth` at a number of degrees a
second (the Third Person Player uses 720).

**Slopes, steps and skin** (Unity's Slope Limit, Step Offset, Skin Width).
`max_slope_degrees` is the steepest ground: it can't walk up anything
steeper and slides down it. `step_offset` (default 0.3, Unity's) is the
highest ledge it climbs without jumping: when a ledge stops a move on the
ground, the move is tried again lifted by the step offset and set down on
the ledge. Going down steps and slopes it keeps to the ground (up to the
step offset) instead of falling off each edge. 0 turns both off.
`skin_width` (default 0.01) is the gap it keeps from what it touches.

**Moving it from code** (Unity's `CharacterController.Move` /
`SimpleMove`). Game code (Rust) asks for each frame's move on the entity's
`CharacterState`, before `PhysicsSetupSystems::Characters`:

| `CharacterState` | |
|--|--|
| `move_input` | A direction (length ≤ 1) walked at `speed`; reset after the move |
| `motion: Option<Vec3>` | A horizontal world velocity for this frame that replaces `move_input × speed` and the built-in input (dodges, sprints, lunges at their own speed); `y` is not used; reset after the move |
| `velocity` | The last move's velocity; its `y` carries over (set it for a jump of the game's own) |
| `jump` | Jump at `jump_speed` this frame if grounded |
| `gravity_scale` | Gravity multiplier, kept until changed (1 = `gravity`, 0 = hang: a wall cling) |
| `add_impulse(v)` / `push` | A knock-back: the sideways part goes into `push`, added to every move and slowing down at `push_deceleration` (units/s²), stopping at walls; the upward part into `velocity.y` |

**What the move did** (Unity's `collisionFlags`, `isGrounded`,
`OnControllerColliderHit`). After the move, `CharacterState` has
`grounded`, `collision_flags` (`below` = ground it stands on, also the top
of a ledge it is perched on; `sides` = walls and slopes too steep to stand
on; `above` = a ceiling) and `hits`: what the move pushed into
(`ControllerHit { other, point, normal }`, the normal pointing out of
`other`). The controller also sends these messages from the move that saw
it happen (read them with a `MessageReader` after
`PhysicsSetupSystems::Characters`, no need to compare `grounded` with last
frame's):

| Message | When |
|--|--|
| `CharacterLanded { entity, fall_speed }` | The move touched down (also a character's first frame on the ground) |
| `CharacterLeftGround { entity, jumped }` | The move left the ground; `jumped` = it went up (a jump, a launch), false = walked off a ledge |
| `ControllerColliderHit { entity, other, point, normal, move_direction }` | One per hit, every frame the move pushes into it (the ground too while gravity presses it down) |

Scripts get the same as `this.move_velocity(v)`, `this.set_gravity_scale(s)`,
`this.apply_impulse(v)`, `this.collision_flags()` and the callbacks
`on_landed(fall_speed)`, `on_left_ground(jumped)`, `on_controller_hit(hit)`
(see [Scripting](#scripting)).

**A model on the character.** The controller and its capsule live on the
parent object; put the visible model (an imported glTF, dragged from the
Assets panel) on a child. The child follows and turns with the parent; its
bottom should sit at the parent's origin (the capsule's bottom). Don't give
the model child a `Collider3d`.

### `ThirdPersonCamera` (Cinemachine FreeLook and 3rd Person Follow, lite)

Type path `editor_physics::third_person::ThirdPersonCamera` (Add Component ▸
Behaviour). Put it on the `GameCamera`. While playing it orbits the object
named in `target` and looks along its orbit through the pivot
(`pivot_offset` above the target's origin, about shoulder height), or past
it over a shoulder:

| Field | |
|-------|--|
| `target` | The object to orbit, by name |
| `pivot_offset` | The point it orbits and looks at, from the target's origin (0, 1.4, 0) |
| `shoulder_offset` | Cinemachine's Shoulder Offset: from the pivot in the orbit's own turned axes (x right, y up, z back). (0.6, 0, 0) sits over the right shoulder so the screen centre clears the character; 0 (the default) orbits the pivot itself |
| `camera_side` | 0..1: 1 = the shoulder offset as it is (right), 0 = mirrored (left), 0.5 = centred; blend it to swap shoulders (1) |
| `vertical_arm_length` | Cinemachine's Vertical Arm Length: from the shoulder up along the camera's own up, so looking up and down swings round a point above the shoulder (0) |
| `distance`, `min_distance`, `max_distance` | Start distance and the zoom range (4, 1.5 – 8) |
| `zoom_per_wheel_line`, `zoom_speed` | Units per mouse-wheel line; units per second for a held D-pad |
| `start_pitch_degrees`, `min_pitch_degrees`, `max_pitch_degrees` | How far it looks down at the start (15°) and the up / down limits (-40° – 70°) |
| `mouse_sensitivity` | Degrees per pixel of mouse movement (0.15) |
| `stick_speed_degrees` | Degrees per second with the right stick fully over (180) |
| `invert_y` | Mouse up looks down |
| `look_action`, `zoom_action` | The input actions it reads ("Look": mouse movement + right stick; "Zoom": its y, mouse wheel + D-pad up / down) |
| `follow_damping` | Seconds to make up most of the gap to a moving target or a new zoom (0.05; 0 = sticks to it) |
| `avoid_walls`, `collision_radius` | Sphere-casts from the pivot out to the shoulder (so the shoulder never goes into a wall beside the player), then from there back to the camera, and pulls in in front of what they hit (every layer but Ignore Raycast; sensors and the target with its children are left out). It snaps in and eases back out |
| `lock_cursor` | Lock and hide the cursor when the camera starts and on each click in the game (in the editor Esc frees it; click the Game view to take it again) |
| `aim_action` | A Button input action that aims while held (e.g. "Aim" on the right mouse button). Empty (the default): only game code and scripts aim it |
| `aim_fov_degrees`, `aim_distance`, `aim_shoulder_offset`, `aim_mouse_sensitivity` | What aim mode blends to: the field of view (40; the `GameCamera`'s own otherwise), the camera distance (2), the shoulder offset ((0.6, 0.1, 0)) and the mouse sensitivity (0.05) |
| `aim_blend_seconds` | Seconds to blend into aim mode and back out (0.15; 0 = at once) |

Play starts it behind the target (facing the way the target faces), at
`distance` and `start_pitch_degrees`; Stop puts the camera back where it was.
The mouse counts per pixel and the stick per second (the input action tells
which one moved it: `ActionState::from_pointer`, Unity's
`IsCurrentDeviceMouse`). A project.ron written before the Zoom action
existed has no zoom until you add it (Project Settings ▸ Input ▸ + Action,
or Reset to Defaults). Scenes saved before the shoulder and aim fields
existed load with the defaults above (the same framing as before).

**Steering it from code.** Game code sends an
`editor_runtime::camera_rig::CameraRigRequest` (also re-exported as
`editor_physics::third_person::CameraRigRequest`) to one camera
(`CameraRigRequest::on(camera, action)`) or to every one
(`CameraRigRequest::all(action)`); the camera handles it the next time it
updates. The actions (`CameraRigAction`):

| Action | |
|--------|--|
| `Aim(bool)` | Aim mode on / off (blends over `aim_blend_seconds`). Send it when aiming starts and stops, or every frame with the current value; the latest request (or aim action press / release) wins |
| `Look(direction)` | Look along a world direction: yaw and pitch (within the limits) |
| `Face(direction)` | Face a world direction on the ground: yaw only, the pitch stays (a respawn: the spawn point's forward) |
| `Reset` | Back to how Play started it: behind the target, start pitch and distance, no aim, no glide |
| `Cut` | The target was teleported: jump to it this frame instead of easing across (Cinemachine's `OnTargetObjectWarped`) |

```rust
fn after_respawn(mut rig: MessageWriter<CameraRigRequest>, cam: Entity, spawn: Transform) {
    rig.write(CameraRigRequest::on(cam, CameraRigAction::Cut));
    rig.write(CameraRigRequest::on(cam, CameraRigAction::Face(spawn.forward().as_vec3())));
}
```

Read the angles from `ThirdPersonCameraState` (`yaw`, `pitch`, `aiming`,
`aim_blend`); don't write it. Scripts: `camera_aim(true)`,
`camera_look(dir)`, `camera_face(dir)`, `camera_reset()` (see
[SCRIPTING.md](SCRIPTING.md#camera)). Camera shake is
`editor_gameplay::CameraImpulse` (a `CameraEffects` on the camera listens;
see [COMPONENTS.md](COMPONENTS.md#camera-shake-cameraimpulse-cinemachine-impulse)):
it goes on top of where this camera puts itself.

**GameObject ▸ Character ▸ Third Person Player** (`editor.spawn` kind
`third_person_player`) builds the Starter Assets setup: a "Player" with a
`CharacterController3d` (`relative_to` the camera) and a blue capsule "Body"
child as a stand-in model, and the scene's primary 3D `GameCamera` (or a new
"Main Camera") with a `ThirdPersonCamera` targeting the Player, placed behind
it. A `FollowTarget` on that camera is taken off (they would fight). Replace
the Body with your model: drag the model under the Player, then delete the
Body. Try it in `sample_project/assets/scenes/third_person_demo.scn.ron`:
WASD walks, the mouse looks, Space jumps, the wheel zooms; climb the boxes
and the ramp, and turn the camera toward the wall behind the start to see it
pull in.

### `Joint3d` (Unity's Fixed / Hinge / Spring / Character / Configurable Joint)

On a body (`RigidBody3d`): ties it to the body named in `connected_body`, or
to a fixed point in the world when that is empty (Unity's empty Connected
Body). `kind`:

| Kind | Unity | Allows |
|---|---|---|
| `Fixed` | Fixed Joint | nothing: the bodies move as one |
| `Hinge` | Hinge Joint | turning around `axis` (doors, wheels, levers) |
| `Slider` | Configurable Joint, one free axis | sliding along `axis` (drawers, pistons) |
| `Ball` | Character Joint | turning any way around the anchor (chains, ragdolls) |
| `Spring` | Spring Joint | stretching, pulled back to the starting distance |

`anchor` is where the joint is, in this object's space (scale included);
`axis` is in this object's space too. `use_limits` with `min` / `max` limits
the motion: degrees for a Hinge (a Ball's swing cone uses `max`), metres for a
Slider or Spring. `spring`: a Spring's stiffness in N/m (others: 0 = rigid,
any other value softens it). `use_motor`, `motor_speed` (degrees or metres a
second) and `motor_force` drive a Hinge or Slider like Unity's motor.
`break_force` (newtons, 0 = never) breaks the joint when it pulls harder; the
object's scripts get `fn on_joint_break(force)` (Unity's OnJointBreak).
`enable_collision` lets the two bodies collide (off by default, as in Unity).

While playing each `Joint3d` becomes an avian joint entity (`FixedJoint`,
`RevoluteJoint`, `PrismaticJoint`, `SphericalJoint`, `DistanceJoint`) built
from the anchor's world position and the body's rotation when Play starts or
the component changes; a world anchor is a static body at that point. Stop
removes them (`runtime::play::StopCleanup`). The Scene view draws joints with
the collider wireframes, in front of meshes: the anchor, the axis (a ring
around a hinge's) and a line to the connected body.

## Hitboxes (Unity's child colliders on bones)

A shot should hit the head, not the movement capsule. A **hitbox** is an
object under a model's bone with a `Collider3d` and a `Hitbox` component
(`editor_runtime::hitbox`): `name` is what hits report (`head`, `torso`,
`limb` or any name), `damage_multiplier` what the game multiplies damage by
(head 2, torso 1, limb 0.75 to start).

**Create Hitboxes** (a model's Inspector card, section "Hitboxes & Ragdoll";
`editor.create_hitboxes`; Unity's Ragdoll Wizard bone mapping) puts one
under each main bone, sized from the bone lengths and the mesh bounds:

- a **humanoid** (its rig settings' avatar, else one found from the bone
  names: Mixamo, Rigify, Unreal, Biped): the wizard's 11 parts, a box on the
  pelvis (hip joints to spine, as wide as the hips) and the chest (spine to
  neck, as wide as the shoulders), a capsule on the head (to its end bone)
  and on each upper / lower arm and leg (to the elbow / hand, knee / foot);
- any other model (a creature like the Fox): the bones **named** like a head,
  spine, hips, pelvis, chest, arms and legs (not hands, feet, toes, fingers,
  tails, ends or helpers), or the bones you tick in the card's bone list
  (`bones` in the API). Each is a capsule from the bone to the next ticked
  bone of the same kind below it (hips to spine, thigh to shin), else to its
  child most in line with it, else on along the bone; its radius a share of
  its length (head 0.5, torso 0.45, limb 0.22), at most half the body's
  narrowest width (the mesh bounds).

The hitboxes go on the **Hitbox** layer (added to Project Settings ▸ Physics
when the project lacks it) and replace the model's earlier ones; one undo
step. They are added objects of the model instance, so the scene saves them
and they come back under their bones whenever the model respawns. The Scene
view draws them with the collider wireframes, in red, following the bones
(an animation preview moves them too).

**In Play** each hitbox is its own kinematic body (`editor_physics::hitbox`):

- It **follows the pose that is drawn**: in `PostUpdate`, after the
  animation, the IK and transform propagation, its physics pose is copied
  from its world transform (only hitboxes that moved; nothing runs without
  hitboxes), so the next physics step and every query after it see it.
- It **never joins the character's body** (a collider under a character
  controller or rigid body would otherwise become part of it) and **never
  touches character controllers**: a controller's move-and-slide passes
  through every hitbox, its own and other characters', and avian's collision
  hooks drop contacts between hitboxes and controller capsules. No layer
  setup is needed for that.
- **Queries report it**: `QueryHit::body` of a hitbox is its *character*
  (the nearest object above it with a `CharacterController3d` or
  `RigidBody3d`, else its model), so `QueryFilter::excluding([me])` passes
  through my own hitboxes. `PhysicsQueries::hitbox(hit.entity)` (Rust),
  `hit.hitbox` (scripts: `#{ name, multiplier, bone, character }` or `()`)
  and `editor.raycast`'s `hitbox` (`{name, damage_multiplier, bone,
  bone_path, character}`) tell which part of which character was hit.
- A character's movement capsule is in front of its hitboxes, so shoot on
  the layers that matter: put characters' controllers on their own layer
  (e.g. "Character") and cast on `["Default", "Hitbox"]`, as in Unity.

```rust
let shots = q.layers(&["Default", "Hitbox"]).unwrap();
let filter = QueryFilter::new().with_layers(shots).excluding([shooter]);
if let Some(hit) = q.raycast(from, dir, 100.0, &filter) {
    let mult = q.hitbox(hit.entity).map_or(1.0, |h| h.damage_multiplier);
    // hit.body is the character that was hit
}
```

A `Collider3d` you put on a bone yourself (without `Hitbox`) follows the
bone too, one physics step behind and without the IK: under a character
controller it is a static collider of its own, under a `RigidBody3d` it is
part of that body (as in Unity). Add a `Hitbox` to make it a hitbox.

## Ragdoll (Unity's Ragdoll Wizard)

**Create Ragdoll** (the same card, after Create Hitboxes;
`editor.create_ragdoll {entity, total_mass}`) puts a `Ragdoll` on the model:
each hitbox is a part, hanging from the nearest hitbox above it (the hips'
is the root), with its mass (`total_mass`, default 70 kg, shared by the
parts' volumes) and its joint, Unity's Character Joint mapped to avian's:

| Part | Joint |
|--|--|
| root (pelvis) | none: it carries the others |
| head | ball: swing 40 degrees, twist 30 |
| chest, spine | ball: swing 25, twist 20 |
| upper arm, thigh (hangs from the torso) | ball: swing 70, twist 35 |
| lower arm, shin (hangs from a limb) | hinge: from straight to 140 degrees |

A ball is avian's `SphericalJoint` (twist about the bone, a swing cone); a
hinge is a `RevoluteJoint` about the axis the limb is bent about when the
ragdoll turns on (straight: the model's sideways axis, either way). Edit the
parts in the `Ragdoll` card: a table of the parts (each part's bone and the
one it hangs from by name, the full path on hover; its mass; its joint and
limits in degrees) under the total mass.

**Root motion**: an Animator with Apply Root Motion on a `RigidBody3d` (or
under one) or a `CharacterController3d` hands its clips' root motion to that
body as a velocity (see COMPONENTS.md, Root motion; `physics/src/root_motion.rs`).

**One explicit state** (`RagdollState`, set when Play starts): `Animated`,
the parts are kinematic hitboxes following the animation; `Ragdoll`, they
are dynamic bodies. Only a `RagdollRequest` changes it:

- `Enable { impulse, point }` (scripts: `this.ragdoll(true)` or
  `this.ragdoll(true, impulse, point)`; `editor.ragdoll {on: true}`; the
  card's "Ragdoll on" while playing): the joints are built from the pose at
  that moment (limits are measured from it), the parts become dynamic
  (their mass by collider density), the Animator stops moving their bones
  (`AnimatedBy` comes off them), and the part nearest `point` gets the
  impulse. From then on the bones follow the bodies (after each physics step,
  and again after the animation in `PostUpdate`). On a ragdoll that is on
  already, only the impulse is applied.
- `Disable` (`this.ragdoll(false)`): the parts are kinematic again, the
  animation gets the bones back, the joints go. The pose snaps to the
  animation (no blend).

A ragdoll never pushes against its own character controller (see
Hitboxes), so it can lie where the character stood; stop moving the
character (it is dead) while the ragdoll is on. Stop puts everything back.

## Physics materials (Unity's Physic Material)

A `*.physics.ron` file (Assets ▸ Create ▸ Physics Material) holds how a
collider slides and bounces, shared by every `Collider3d` that names it in
`material` (drop the file on an object, or pick it in the field):

```ron
(
    dynamic_friction: 0.6,   // while sliding: 0 = ice, 1 = rubber
    static_friction: 0.6,    // holding a resting object in place
    bounciness: 0.0,         // 0 = no bounce, 1 = keeps all its speed
    friction_combine: Average,  // Average | Minimum | Multiply | Maximum
    bounce_combine: Average,
)
```

Missing fields take Unity's defaults (above). The combine modes say how two
touching colliders' values mix; when they differ, Maximum wins over
Multiply, Minimum and Average, as in Unity. The file is a Bevy asset
(`editor_runtime::physics_material`), turned into avian's `Friction` and
`Restitution` by the physics crate when a collider is built or changes, and
for every user when the file loads or changes, so editing it (the
Inspector writes the file) updates every collider using it, also while
playing.

## Collision layers (Unity's Layers + Layer Collision Matrix)

Edit ▸ Project Settings ▸ Physics lists the project's layers (`project.ron`
`physics.layers`, at most 32; Unity's built-ins Default, Ignore Raycast,
Water, UI to start) and the Layer Collision Matrix: untick a box and those
two layers pass through each other (saved as `physics.ignored_pairs`, by
name). A `Collider3d` or `CharacterController3d` names its `layer`; a name
that isn't a layer counts as the first one (the Inspector shows it in red).
While playing each collider gets avian `CollisionLayers` (its layer's bit;
the bits of the layers it collides with), again for all of them when the
settings change. Queries (scripts' `raycast`, Rust's `PhysicsQueries`, the
editor's `editor.raycast`) skip the Ignore Raycast layer, as Unity's do;
`raycast_layers(origin, dir, max, ["Enemy", "Default"])` hits only the
layers named (the casts and overlap queries likewise; see
[Queries](#queries-unitys-physicsraycast-spherecast-overlapsphere)). A character
controller moves only against the layers its layer collides with. Renaming a layer in the settings updates the matrix,
not the colliders that named the old name (they fall back to the first
layer until set again).

## Play mode

- Physics only advances while playing: avian's `Time<Physics>` is paused in
  Editing and Paused (⏭ Step advances it one frame).
- When play starts (and whenever an authoring component changes while playing),
  `PhysicsSetupSystems::Apply` (in `Update`) inserts `RigidBody`, `Collider`,
  `Friction`, `Restitution`, `Mass`, `LockedAxes`, `SweptCcd`, `Sensor`,
  `CollisionEventsEnabled`… Removing an authoring component during play removes
  its avian components.
- Stop restores the pre-play snapshot and removes all components added while
  playing, so nothing avian-related is left behind or saved.
- avian runs in `FixedPostUpdate` (64 Hz), so motion may look slightly
  stepped at other frame rates; set a body's `interpolation` to `Interpolate`
  (or `Extrapolate`) to smooth it.

## Collider gizmos

In the editor's Scene view, colliders are drawn as green wireframes (sensors in
yellow, character capsules in blue) on the editor-only render layer 31. While
editing they are drawn from the authoring data (mesh shapes show their
bounds); while playing, the editor draws the real avian colliders near the
Scene camera (sleeping bodies are dimmer): those within 150 m, and of
heightfields and big triangle meshes only the cells within 40 m, under a
line budget. Avian's own `PhysicsDebugPlugin` isn't used: it took 36 ms a
frame on Capture Kit's terrain and resets rigid-body mesh visibility
whenever a gizmo setting changes. Toggle them with **Window ▸ Show Physics
Colliders** (`PhysicsDebugSettings::show_colliders`). Games built with the
player have no layer-31 camera, so nothing is drawn there.

## Physics Debugger (Unity's Window ▸ Analysis ▸ Physics Debugger)

**Window ▸ Physics Debugger** (or `editor.show_tab {tab: "physics_debugger"}`):

- **Scene view**: colliders on / off, filtered by Static, Dynamic,
  Kinematic (blue; character controllers count here), Triggers and
  Sleeping; **Contacts** draws contact points (red) and their normals
  (yellow, longer for a harder push) near the Scene camera while playing,
  under a budget. Off by default.
- **Simulation** (while playing): dynamic / kinematic / static bodies and
  how many sleep, colliders and triggers, pairs with overlapping bounds and
  touching pairs, contact points, joints.
- **Selected body**: kind, mass, center of mass (local and world), inertia
  tensor, velocity and speed, angular velocity, sleeping, its colliders, and
  what it touches (points, impulse, overlap), hardest push first; click a
  name to select it.
- **Queries** (Edit mode too): cast a Ray, Sphere, Box (half extents,
  rotation) or Capsule (radius, height) with a max distance, layers, a
  trigger rule (Use Global / Ignore / Collide) and All hits. **◎ Cast in
  Scene view** turns on a Scene-view tool: a click casts from the camera
  through the cursor; a press on a surface and a drag casts from just off
  that surface toward where you let go (Esc or Done ends it). **Cast** uses
  the Origin / Direction fields. The cast is drawn (blue: missed, orange:
  hit; the shape where it hit in red, normals in yellow) until the next one
  or Clear, and its hits are listed: click one to select it. **Show script
  queries**: every raycast, shape cast and overlap that scripts and Rust game
  code (`PhysicsQueries`) make is drawn for N frames (default 30).
  `editor.physics_debug_query` does all of it for the API (settings, `origin`
  casts, `tool`, `record_script_queries`, `frames`, `clear`); the Scene-view
  tool works with `editor.ui_click` / `editor.ui_drag`.

Recording is explicit: each query function calls `PhysicsQueryLog::record`
(a no-op while off; game systems share it through a lock, scripts hand
their frame's queries over after running), and the drawer takes a frame's
records in once a frame (`next_frame`), dropping those older than `frames`.
The buffer holds at most 512.

The contract lives in the runtime crate (`editor_runtime::physics_debug`):
`PhysicsDebugSettings` (what is drawn) and `PhysicsDebugQueries`, one-shot
systems the physics crate registers (`stats`, `body`). The panel and
`editor.physics_debug {entity?, settings?}` run them when they want
numbers, so nothing is measured while nobody looks, and the editor needs
no dependency on the physics crate.

## Scripting

With the `physics` cargo feature of `editor_scripting` (enabled by
`game_plugins`), Rhai scripts get:

| | |
|--|--|
| `this.velocity`, `this.angular_velocity` | Get / set (Vec3, world space; angular in rad/s) |
| `this.apply_impulse(v)`, `this.apply_angular_impulse(v)` | Instant change of momentum |
| `this.apply_force(v)`, `this.apply_torque(v)` | Continuous push for this frame (call every frame) |
| `raycast(origin, dir, max)`, `raycast(origin, dir, max, ignore)` | Map `#{hit, point, normal, distance, entity}` (`entity` is `()` when nothing was hit); skips the Ignore Raycast layer |
| `raycast_layers(origin, dir, max, ["Enemy"])`, `raycast_layers(origin, dir, max, layers, ignore)` | The same, hitting only colliders on those layers (an unknown name is an error listing the layers) |
| `overlap_sphere(center, radius)`, `overlap_box(center, half_extents)` | The colliders inside (an array of objects; Unity's `Physics.OverlapSphere` / `OverlapBox`, the box axis-aligned); all layers but Ignore Raycast, triggers included |
| `check_sphere(center, radius)` | Whether anything is inside (Unity's `Physics.CheckSphere`) |
| `overlap_sphere_layers(c, r, ["Enemy"])`, `overlap_box_layers(..)`, `check_sphere_layers(..)` | The same on those layers only |
| `raycast_all(origin, dir, max)` | Every hit along the ray, nearest first (Unity's `Physics.RaycastAll`) |
| `sphere_cast(origin, radius, dir, max)`, `capsule_cast(p1, p2, radius, dir, max)`, `box_cast(center, half_extents, dir, max)` | The first collider the shape meets moving along `dir`, as a `raycast` map (Unity's `SphereCast` / `CapsuleCast` / `BoxCast`); an extra last argument is an object to ignore; `..._layers(.., ["Enemy"])` forms |
| `overlap_capsule(p1, p2, radius)`, `check_box(center, half_extents)`, `check_capsule(p1, p2, radius)` | Unity's `OverlapCapsule`, `CheckBox`, `CheckCapsule`; `overlap_capsule_layers(..)` |
| `sphere_cast_all(..)`, `capsule_cast_all(..)`, `box_cast_all(center, half, rotation, dir, max)`, `raycast_all(o, dir, max, layers)` | Every hit, nearest first (Unity's `*All`); optional layers, then a trigger rule `"use_global"` / `"ignore"` / `"collide"` |
| `sphere_cast(o, r, dir, max, layers, triggers)`, `capsule_cast(.., layers, triggers)`, `box_cast(center, half, rotation, dir, max, layers_or_ignore[, triggers])` | A layer list in the ignore slot (`[]` = default layers), turned boxes (Euler degrees), trigger rules |
| `overlap_box(center, half, rotation)`, `overlap_box_layers(center, half, rotation, layers)`, `check_box(center, half, rotation)` | Turned boxes |
| `this.add_force(v, mode)`, `add_relative_force`, `add_torque`, `add_relative_torque`, `add_force_at_position(f, p, mode)`, `add_explosion_force(force, center, radius, upwards, mode)` | Unity's, with a ForceMode `"force"` / `"acceleration"` / `"impulse"` / `"velocity_change"` ([Forces](#forces-unitys-rigidbodyaddforce-and-friends)) |
| `this.sleep()`, `this.wake_up()`, `this.is_sleeping()`, `this.move_position(p)`, `this.move_rotation(degrees)`, `this.closest_point(p)` | Unity's `Sleep`, `WakeUp`, `IsSleeping`, `MovePosition`, `MoveRotation`, `Collider.ClosestPoint` |
| `this.move(dir)`, `this.jump()`, `this.grounded` | Character controller |
| `this.move_velocity(v)`, `this.set_gravity_scale(s)`, `this.is_grounded()`, `this.collision_flags()` | Character controller: move at a velocity this frame (`y` ignored), gravity on / off, `#{below, sides, above}`; `this.apply_impulse(v)` pushes it (a knock-back) |
| `fn on_landed(fall_speed)`, `fn on_left_ground(jumped)`, `fn on_controller_hit(hit)` | Character controller: its move touched down / left the ground / pushed into a collider (`hit.other`, `hit.point`, `hit.normal`, `hit.move_direction`) |
| `fn on_collision(other)` | Called when this entity's collider starts touching another |
| `fn on_trigger(other)` | Same, when one of the two is a sensor |
| `fn on_collision_exit(other)`, `fn on_trigger_exit(other)` | They stopped touching (Unity's OnCollisionExit / OnTriggerExit); `other.exists` is false when it was destroyed |

Colliders are created on the first frame of play and get their first position
in the next physics step, so raycasts done in `start()` hit nothing (Rust:
wait for `PhysicsReady`, below).

## Collisions, triggers and forces in Rust

All of it is in `engine::prelude`. The events fire only while playing.

**Contacts** (`editor_physics::contacts`). A collider built from a
`Collider3d` reports its contacts; nothing to add. When two colliders start
or stop touching, each side hears it: its rigid body's object (a collider
without a `RigidBody3d` is its own) and, when the collider is a child of
that body, the collider's object too. `other` is the other side's body
object (its collider when it has none), `other_collider` the other collider,
`collider` the one of yours that touched. A sensor on either collider makes
it a trigger (a trigger's exit stays one after the sensor is gone). Rhai's
`on_collision` / `on_trigger` / `_exit` get the same news (the
`Contact` messages), so both hear the same thing, in `Update`
(`PhysicsSetupSystems::Contacts`, before `Apply`).

| Rust | Unity |
|--|--|
| `On<CollisionEnter>` | `OnCollisionEnter` (`other`: `collision.gameObject`; contact points: avian's `Collisions::get(hit.collider, hit.other_collider)`) |
| `On<CollisionExit>` | `OnCollisionExit` |
| `On<TriggerEnter>` | `OnTriggerEnter` |
| `On<TriggerExit>` | `OnTriggerExit` (also when one of the two was removed) |

```rust
#[observer]
fn entered(hit: On<TriggerEnter>, zones: Query<(), With<TriggerZone>>, names: Query<NameOrEntity>) {
    if zones.contains(hit.entity) {
        info!("'{}' entered", names.get(hit.other).unwrap());
    }
}
```

The same four are messages too (`MessageReader<TriggerEnter>`, as
`CharacterLanded`), and `MessageReader<Contact>` reads all of them in order
(`contact.kind`: `ContactKind::CollisionEnter`…).

**Physics is ready** (no Unity counterpart: Unity's colliders are queryable
at once). A collider built from `Collider3d` joins the query tree in the next
physics step. `PhysicsReady` (a message and a global event) comes after the
step that took in what the setup built: Play's first colliders (also for a
scene without any), and again after a scene switch, an `Instantiate`, a
model's mesh arriving. The run condition `physics_ready` is true while
every collider built so far is in. One explicit state, `PhysicsWarmup`:
`Off` → (Play) `AwaitingSetup` → (the setup pass) `AwaitingStep` → (a
physics step) `Ready`, back to `AwaitingStep` when a later pass builds colliders.

```rust
#[system(Update, run_if = physics_ready)]
fn look_down(mut commands: Commands, physics: PhysicsQueries, balls: Query<(Entity, &Transform), (With<Ball>, Without<GroundChecked>)>) {
    for (ball, at) in &balls {
        let hit = physics.raycast(at.translation, Vec3::NEG_Y, 10.0, &QueryFilter::new().excluding([ball]));
        info!("ground: {hit:?}");
        commands.entity(ball).insert(GroundChecked);
    }
}
```

Without a marker component: `Query<.., Added<Ball>>` in such a system also
sees each ball once. A system that its run condition skips keeps the time of
its last run, so the balls that started while it waited are still "added"
when it first runs (the sample project's `src/launcher.rs` does this).

**Forces** (Unity's `Rigidbody.AddForce` family, see
[Forces](#forces-unitys-rigidbodyaddforce-and-friends)): queue `push_body`
from any system with `commands.entity(e).push_body(BodyPush::..)`
(`BodyCommandsExt`; `e` is the body or one of its colliders). What can't be
pushed (not simulated yet, Kinematic, Static, gone) is dropped with a debug
log line, as Unity ignores it.

| Rust | Unity |
|--|--|
| `BodyPush::force(v, ForceMode::Force)`, `::impulse(v)`, `::velocity_change(v)` | `AddForce(v, mode)` |
| `BodyPush::force(v, mode).relative()` | `AddRelativeForce` |
| `BodyPush::torque(v, mode)` (`.relative()`) | `AddTorque` (`AddRelativeTorque`) |
| `BodyPush::at_position(v, point, mode)` | `AddForceAtPosition` |
| `BodyPush::explosion(force, center, radius, upwards, mode)` | `AddExplosionForce` |

```rust
fn jump(mut commands: Commands, keys: Res<ButtonInput<KeyCode>>, balls: Query<Entity, With<Ball>>) {
    for ball in &balls {
        if keys.just_pressed(KeyCode::Space) {
            commands.entity(ball).push_body(BodyPush::impulse(Vec3::Y * 5.0));
        }
    }
}
```

Directly, this frame: avian's `Forces` query data (with its traits
`ReadRigidBodyForces` / `WriteRigidBodyForces`, also in the prelude):
`forces.apply_force(v)`, `apply_linear_impulse(v)`, `apply_torque(v)`,
`linear_velocity()`, `*forces.linear_velocity_mut() = v`. It matches a body
once avian's components are on it (after Play's setup pass; under
`physics_ready` it always does).

**Velocity** (Unity's `Rigidbody.velocity` / `angularVelocity`): the
`LinearVelocity` / `AngularVelocity` components (world space; set them to
change it), or `CharacterState::velocity` on a character controller.

```rust
fn report(balls: Query<(&LinearVelocity, &AngularVelocity), With<Ball>>) {
    for (v, w) in &balls {
        info!("speed {}, spin {}", v.0.length(), w.0);
    }
}
```

**The screen** (Unity's `Screen`, `Input.mousePosition`,
`Camera.main.ScreenPointToRay`, `WorldToScreenPoint`): the `GameScreen`
system parameter (`editor_runtime::game_screen_param`). `camera()` is
Unity's `Camera.main` (the primary `GameCamera`, else an active camera, else
the highest order: what Rhai's `mouse_ray()` uses), `cursor()` (`None`
outside the window), `size()`, `mouse_ray()`, `screen_ray(point)`,
`world_to_screen(point)`. Pixels from the top left. In the editor it is the
Game view, in the game's own pixels (see GAME_CODE.md, "The Game view is
the game's window, scaled"), as in the player.

```rust
fn click(mouse: Res<ButtonInput<MouseButton>>, screen: GameScreen, physics: PhysicsQueries, mut commands: Commands) {
    if mouse.just_pressed(MouseButton::Left)
        && let Some(ray) = screen.mouse_ray()
        && let Some(hit) = physics.raycast(ray.origin, *ray.direction, 200.0, &QueryFilter::new())
    {
        commands.entity(hit.entity).push_body(BodyPush::impulse(*ray.direction * 10.0));
    }
}
```

## Queries (Unity's `Physics.Raycast`, `SphereCast`, `OverlapSphere`...)

One set of rules for every caller (`editor_runtime::physics_query`):

- **Layers** (`QueryLayers`): `Default` is every layer but Ignore Raycast
  (Unity's `DefaultRaycastLayers`), `All`, or `Mask(bits)`;
  `QueryLayers::named(settings, &["Enemy"])` turns names into bits (an
  unknown name is an error listing the project's layers).
- **Triggers** (`QueryTriggers`, Unity's `QueryTriggerInteraction`):
  `UseGlobal` (the default: Project Settings ▸ Physics ▸ **Queries Hit
  Triggers**, `physics.queries_hit_triggers` in `project.ron`, on by default
  as Unity's `Physics.queriesHitTriggers`), `Ignore` or `Collide`
  (`QueryFilter::ignore_triggers()` / `hit_triggers()` / `with_triggers(..)`).
  `QueryProject` carries what a project's settings mean (the Default layers'
  mask, Queries Hit Triggers). The editor's `editor.raycast` / `overlap` /
  `shape_cast` ignore triggers unless `include_triggers: true` or
  `triggers: "use_global" | "collide"`.
- **Exclusions**: the entities in `QueryFilter::exclude` are passed through,
  and so are the child colliders of an excluded rigid body.
- **Results** (`QueryHit`): `entity` (the collider), `body` (its
  `RigidBody3d` or character controller; `None` for a static collider),
  `point`, `normal`, `distance` (along the unit direction). A ray that
  starts inside a collider hits it at distance 0; so does a shape cast that
  starts overlapping one.

### Rust games: `PhysicsQueries`

A system parameter in `editor_physics` over avian's `SpatialQuery` (its
bounding volume tree), for Play mode:

```rust
use editor_physics::{PhysicsQueries, QueryFilter};

fn aim(q: PhysicsQueries, me: Query<(Entity, &GlobalTransform), With<Player>>) {
    let Ok((e, at)) = me.single() else { return };
    // Not myself (nor my weapon models), and not through triggers.
    let filter = QueryFilter::new().excluding(q.hierarchy(e)).ignore_triggers();
    if let Some(hit) = q.raycast(at.translation(), at.forward().into(), 100.0, &filter) {
        info!("{} at {} (normal {})", hit.entity, hit.point, hit.normal);
    }
    let enemies = q.layers(&["Enemy"]).unwrap();
    let near = q.overlap_sphere(at.translation(), 5.0, &QueryFilter::new().with_layers(enemies));
}
```

| Method | Unity |
|--|--|
| `raycast(origin, dir, max, &filter)`, `raycast_where(.., keep)` | `Physics.Raycast` (`keep(entity)` false passes through, e.g. dead characters) |
| `raycast_all(origin, dir, max, &filter)` | `Physics.RaycastAll`, nearest first |
| `sphere_cast(origin, radius, dir, max, &filter)` | `Physics.SphereCast` |
| `capsule_cast(p1, p2, radius, dir, max, &filter)` | `Physics.CapsuleCast` (the end spheres' centers) |
| `box_cast(center, half_extents, rotation, dir, max, &filter)` | `Physics.BoxCast` |
| `shape_cast(&QueryShape, ..)`, `shape_cast_where(.., keep)` | any of them |
| `sphere_cast_all`, `capsule_cast_all`, `box_cast_all`, `shape_cast_all(&QueryShape, ..)` | `Physics.SphereCastAll` / `CapsuleCastAll` / `BoxCastAll`, nearest first |
| `overlap_sphere`, `overlap_box`, `overlap_capsule`, `overlap(&QueryShape, &filter)` | `Physics.OverlapSphere` / `OverlapBox` / `OverlapCapsule` |
| `check_sphere`, `check_box`, `check_capsule`, `check(&QueryShape, &filter)` | `Physics.CheckSphere` / `CheckBox` / `CheckCapsule` |
| `layers(&["Enemy"])`, `hierarchy(root)`, `body_of(collider)` | layer masks, "ignore myself and my children", `hit.rigidbody` (a hitbox's: its character) |
| `hitbox(collider)` | which hitbox was hit: name, damage multiplier, bone, character ([Hitboxes](#hitboxes-unitys-child-colliders-on-bones)) |

The arena test's bot and its gun / blade hit checks use it
(`games/arena_test`).

### Scripts and the editor: `ColliderSet`

Scripts run on a copy of the world, so their queries (`raycast`,
`sphere_cast`, `overlap_sphere`... above) run on `editor_physics::ColliderSet`:
a snapshot of this frame's colliders with the same queries and the same
filter. The editor's level-building queries (`editor.raycast`,
`editor.overlap`, `editor.bounds`, `editor.drop_to_ground`, the End key's
Move To Ground; see [LLM_CONTROL.md](LLM_CONTROL.md)) use it through
`editor_runtime::physics_query::PhysicsQueryHooks` (the editor doesn't
depend on this crate): in Edit mode the set is built from the
`Collider3d` / `CharacterController3d` components, with transforms worked out
from the hierarchy, so an object placed a moment ago counts; in Play it is
avian's live colliders. The editor's calls also see render meshes of objects
without a collider (their layer counts as Default). `ColliderSet` also has
`shape_cast_all` and `closest_point(owner, point)` (Unity's
`Collider.ClosestPoint` over an object's colliders or a body's child
colliders). `editor.shape_cast {shape: sphere|box|capsule, center|origin,
radius, half_extents|size, rotation, point1, point2, direction,
max_distance, all, layers, triggers, exclude}` is Unity's
`SphereCast` / `BoxCast` / `CapsuleCast` (and `*All`) on colliders;
`editor.overlap` takes a box `rotation` (Euler degrees).

## Dependency notes

avian3d's features: `3d, f32, parry-f32, default-collider, debug-plugin,
collider-from-mesh, parallel, xpbd_joints` (no `bevy_scene` / `bevy_picking` /
`serialize`). avian3d always enables `bevy_math/approx` (and thus
`glam/approx`), plus `derive_more/default` and `downcast-rs/sync`. Adding it
therefore changes the workspace's Bevy feature set once (a full Bevy rebuild);
the optional features above add no further Bevy features. Use avian directly
(`editor_physics::avian3d`) for anything not covered by the authoring
components, e.g. joints or collision layers.
