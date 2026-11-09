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
values), so an aim or lean layer under a Look At keeps the base pose's
bones where the IK expects them.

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
