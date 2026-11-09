"""RootMotionDummy: a small rigged figure whose Walk clip moves its root bone,
for the sample project's root-motion demo (scenes/RootMotionDemo.scn.ron).

Regenerate (Blender 5.2, headless):

    "C:/Program Files/Blender Foundation/Blender 5.2/blender.exe" --background \
        --python tools/blender/root_motion_dummy.py -- \
        --out sample_project/assets/models/RootMotionDummy.glb [--preview preview.png]

The figure (1.9 m, facing -Y in Blender = +Z in glTF, glTF's front):
an ellipsoid body and a head (with a nose, so its facing shows) on the Hips
bone, a cylinder leg with a foot on each leg bone. The armature: Root (on
the ground, its motion is the root motion) > Hips > LegL / LegR. The meshes
are parented to the bones (no skinning needed for rigid parts).

Clips (24 fps):
  Idle      2 s, in place: the hips breathe up and down.
  Walk      1 s loop: the Root moves forward 1.4 m (1.4 m/s), the legs
            swing, the hips bob; the first and last poses match.
  TurnLeft  1 s: the Root turns 90 degrees to the figure's left, the legs
            shuffle.
"""

import json
import math
import struct
import sys

import bpy
from mathutils import Matrix, Quaternion, Vector

FPS = 24
WALK_SPEED = 1.4  # m/s
HIPS_HEIGHT = 0.9
LEG_X = 0.15


def args():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out, preview = None, None
    i = 0
    while i < len(argv):
        if argv[i] == "--out":
            out = argv[i + 1]
            i += 2
        elif argv[i] == "--preview":
            preview = argv[i + 1]
            i += 2
        else:
            raise SystemExit(f"unknown argument {argv[i]}")
    if not out:
        raise SystemExit("--out <file.glb> is required")
    return out, preview


def material(name, rgb):
    m = bpy.data.materials.new(name)
    m.diffuse_color = (*rgb, 1.0)
    m.use_nodes = True
    bsdf = m.node_tree.nodes.get("Principled BSDF")
    if bsdf:
        bsdf.inputs["Base Color"].default_value = (*rgb, 1.0)
        bsdf.inputs["Roughness"].default_value = 0.7
    return m


def mesh_object(name, op, mat, location, scale=(1, 1, 1), rotation=(0, 0, 0), **kw):
    op(location=location, rotation=rotation, **kw)
    obj = bpy.context.active_object
    obj.name = name
    obj.data.name = name
    obj.scale = scale
    obj.data.materials.append(mat)
    bpy.ops.object.transform_apply(location=False, rotation=True, scale=True)
    bpy.ops.object.shade_flat()
    return obj


def parent_to_bone(obj, arm, bone):
    """Bone-parent `obj` and keep it where it is."""
    bpy.context.view_layer.update()
    world = obj.matrix_world.copy()
    obj.parent = arm
    obj.parent_type = "BONE"
    obj.parent_bone = bone
    bpy.context.view_layer.update()
    obj.matrix_world = world


def build():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.fps = FPS

    # The armature (Blender is Z up; the figure faces -Y).
    bpy.ops.object.armature_add(enter_editmode=True, location=(0, 0, 0))
    arm = bpy.context.active_object
    arm.name = "Armature"
    arm.data.name = "Armature"
    eb = arm.data.edit_bones
    for b in list(eb):
        eb.remove(b)
    root = eb.new("Root")
    root.head, root.tail = (0, 0, 0), (0, -0.3, 0)
    hips = eb.new("Hips")
    hips.head, hips.tail = (0, 0, HIPS_HEIGHT), (0, 0, HIPS_HEIGHT + 0.25)
    hips.parent = root
    for name, x in (("LegL", LEG_X), ("LegR", -LEG_X)):
        leg = eb.new(name)
        leg.head, leg.tail = (x, 0, HIPS_HEIGHT), (x, 0, 0.08)
        leg.parent = hips
    bpy.ops.object.mode_set(mode="OBJECT")

    body_mat = material("Body", (0.18, 0.42, 0.85))
    skin_mat = material("Skin", (0.95, 0.78, 0.62))
    leg_mat = material("Legs", (0.15, 0.15, 0.2))
    nose_mat = material("Nose", (0.9, 0.3, 0.2))

    body = mesh_object("Body", bpy.ops.mesh.primitive_uv_sphere_add, body_mat, (0, 0, 1.28),
                       scale=(0.3, 0.24, 0.45), segments=12, ring_count=8, radius=1.0)
    head = mesh_object("Head", bpy.ops.mesh.primitive_uv_sphere_add, skin_mat, (0, 0, 1.86),
                       segments=12, ring_count=8, radius=0.17)
    # The nose points the way the figure faces (-Y here, +Z in glTF).
    nose = mesh_object("Nose", bpy.ops.mesh.primitive_cone_add, nose_mat, (0, -0.2, 1.86),
                       rotation=(math.radians(90), 0, 0), vertices=8, radius1=0.05, radius2=0.0, depth=0.12)
    for obj in (body, head, nose):
        parent_to_bone(obj, arm, "Hips")
    for name, x in (("LegL", LEG_X), ("LegR", -LEG_X)):
        leg = mesh_object(f"{name}Mesh", bpy.ops.mesh.primitive_cylinder_add, leg_mat, (x, 0, 0.5),
                          vertices=10, radius=0.08, depth=0.82)
        foot = mesh_object(f"{name}Foot", bpy.ops.mesh.primitive_cube_add, leg_mat, (x, -0.06, 0.05),
                           scale=(0.09, 0.15, 0.05), size=1.0)
        for obj in (leg, foot):
            parent_to_bone(obj, arm, name)
    return arm


def rest(arm, bone):
    """The bone's rest rotation in the armature's space."""
    return arm.data.bones[bone].matrix_local.to_3x3().to_quaternion()


def pose_rotation(arm, bone, armature_space):
    """A turn given in the armature's space as the pose bone's own rotation."""
    r = rest(arm, bone)
    return r.inverted() @ armature_space @ r


def pose_location(arm, bone, armature_space):
    """A move given in the armature's space as the pose bone's own location."""
    return rest(arm, bone).inverted() @ Vector(armature_space)


def key(arm, frame, values):
    """Key every bone in `values`: name -> (location, rotation quaternion)."""
    for name, (loc, rot) in values.items():
        pb = arm.pose.bones[name]
        pb.rotation_mode = "QUATERNION"
        pb.location = loc
        pb.rotation_quaternion = rot
        pb.keyframe_insert("location", frame=frame)
        pb.keyframe_insert("rotation_quaternion", frame=frame)


def still(arm):
    return {name: (Vector((0, 0, 0)), Quaternion()) for name in ("Root", "Hips", "LegL", "LegR")}


def swing(arm, name, angle):
    return (Vector((0, 0, 0)), pose_rotation(arm, name, Quaternion(Vector((1, 0, 0)), angle)))


def make_action(arm, name, frames, pose_at):
    """A new action `name` over `frames` frames (frame 0 .. frames: the clip starts at 0 s),
    keyed on every frame from `pose_at(t)` (t: 0..1), pushed to its own NLA
    track so the glTF exporter writes it as its own animation."""
    action = bpy.data.actions.new(name)
    action.use_fake_user = True
    arm.animation_data_create()
    arm.animation_data.action = action
    for f in range(frames + 1):
        key(arm, f, pose_at(f / frames))
    track = arm.animation_data.nla_tracks.new()
    track.name = name
    strip = track.strips.new(name, 0, action)
    if hasattr(strip, "action_slot") and len(action.slots) > 0:
        strip.action_slot = action.slots[0]
    arm.animation_data.action = None
    return action


def animate(arm):
    bpy.context.preferences.edit.keyframe_new_interpolation_type = "LINEAR"

    def idle(t):
        p = still(arm)
        bob = 0.015 * math.sin(2 * math.pi * t)
        p["Hips"] = (pose_location(arm, "Hips", (0, 0, bob)), Quaternion())
        return p

    def walk(t):
        p = still(arm)
        p["Root"] = (pose_location(arm, "Root", (0, -WALK_SPEED * t, 0)), Quaternion())
        bob = 0.03 * math.cos(4 * math.pi * t)
        p["Hips"] = (pose_location(arm, "Hips", (0, 0, bob)), Quaternion())
        a = 0.45 * math.sin(2 * math.pi * t)
        p["LegL"] = swing(arm, "LegL", a)
        p["LegR"] = swing(arm, "LegR", -a)
        return p

    def turn_left(t):
        p = still(arm)
        eased = t * t * (3 - 2 * t)
        # +90 degrees about the up axis: from facing -Y to facing +X, the
        # figure's left (it faces -Y, so its left hand is at +X).
        p["Root"] = (Vector((0, 0, 0)), pose_rotation(arm, "Root", Quaternion(Vector((0, 0, 1)), math.radians(90) * eased)))
        a = 0.2 * math.sin(2 * math.pi * t)
        p["LegL"] = swing(arm, "LegL", a)
        p["LegR"] = swing(arm, "LegR", -a)
        return p

    make_action(arm, "Idle", 2 * FPS, idle)
    make_action(arm, "Walk", FPS, walk)
    make_action(arm, "TurnLeft", FPS, turn_left)
    return walk, turn_left


def check_pose(arm, walk, turn_left):
    """The Root's motion in the armature's space, as the clips mean it."""
    arm.animation_data.action = bpy.data.actions["Walk"]
    bpy.context.scene.frame_set(FPS)
    bpy.context.view_layer.update()
    moved = arm.pose.bones["Root"].matrix.translation
    assert (moved - Vector((0, -WALK_SPEED, 0))).length < 1e-3, f"Walk: the Root ends at {moved}"
    arm.animation_data.action = bpy.data.actions["TurnLeft"]
    bpy.context.scene.frame_set(FPS)
    bpy.context.view_layer.update()
    forward = arm.pose.bones["Root"].matrix.to_3x3() @ arm.data.bones["Root"].matrix_local.to_3x3().inverted() @ Vector((0, -1, 0))
    assert (forward - Vector((1, 0, 0))).length < 1e-3, f"TurnLeft: the Root faces {forward}"
    arm.animation_data.action = None
    print("pose checks passed: Walk moves 1.4 m forward, TurnLeft faces left")


def render_preview(arm, path):
    scene = bpy.context.scene
    arm.animation_data.action = bpy.data.actions["Walk"]
    for track in arm.animation_data.nla_tracks:
        track.mute = True
    scene.frame_set(FPS // 4)
    bpy.ops.mesh.primitive_plane_add(size=6, location=(0, -0.4, 0))
    ground = bpy.context.active_object
    ground.name = "PreviewGround"
    ground.data.materials.append(material("PreviewGround", (0.55, 0.55, 0.5)))
    cam_data = bpy.data.cameras.new("PreviewCam")
    cam = bpy.data.objects.new("PreviewCam", cam_data)
    scene.collection.objects.link(cam)
    cam.location = (2.6, -3.6, 1.8)
    direction = Vector((0, -0.3, 0.95)) - cam.location
    cam.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()
    scene.camera = cam
    sun_data = bpy.data.lights.new("PreviewSun", "SUN")
    sun = bpy.data.objects.new("PreviewSun", sun_data)
    sun.rotation_euler = (math.radians(50), 0, math.radians(30))
    scene.collection.objects.link(sun)
    scene.render.engine = "BLENDER_WORKBENCH"
    scene.display.shading.light = "STUDIO"
    scene.display.shading.color_type = "MATERIAL"
    scene.render.resolution_x = 640
    scene.render.resolution_y = 640
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    print(f"preview: {path}")


def export(path):
    bpy.ops.object.select_all(action="DESELECT")
    bpy.ops.export_scene.gltf(
        filepath=path,
        export_format="GLB",
        export_animations=True,
        export_animation_mode="ACTIONS",
        export_yup=True,
        export_lights=False,
        export_cameras=False,
    )


def check_glb(path):
    with open(path, "rb") as f:
        data = f.read()
    length = struct.unpack_from("<I", data, 12)[0]
    doc = json.loads(data[20:20 + length])
    clips = sorted(a["name"] for a in doc.get("animations", []))
    nodes = [n.get("name") for n in doc.get("nodes", [])]
    print(f"clips: {clips}")
    print(f"nodes: {nodes}")
    assert clips == ["Idle", "TurnLeft", "Walk"], clips
    for bone in ("Root", "Hips", "LegL", "LegR"):
        assert bone in nodes, bone


def main():
    out, preview = args()
    arm = build()
    walk, turn_left = animate(arm)
    check_pose(arm, walk, turn_left)
    export(out)
    check_glb(out)
    if preview:
        render_preview(arm, preview)


main()
