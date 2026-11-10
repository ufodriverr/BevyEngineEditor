"""Run in Blender background mode with a scratch Unity Assets directory after --."""

import math
import sys
from pathlib import Path

import bpy


def reset():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.unit_settings.system = 'METRIC'
    scene.unit_settings.scale_length = 1.0
    scene.render.fps = 24
    scene.frame_start = 1
    scene.frame_end = 25


def mesh_object(name, vertices, polygons):
    mesh = bpy.data.meshes.new(name + 'Geometry')
    mesh.from_pydata(vertices, [], polygons)
    mesh.update()
    uv = mesh.uv_layers.new(name='UVMap')
    for poly in mesh.polygons:
        for corner, loop_index in enumerate(poly.loop_indices):
            uv.data[loop_index].uv = ((0, 0), (1, 0), (1, 1), (0, 1))[corner]
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.collection.objects.link(obj)
    return obj


def export(directory, name, animate):
    bpy.ops.export_scene.fbx(
        filepath=str(directory / name), object_types={'EMPTY', 'MESH', 'ARMATURE'},
        axis_forward='-Z', axis_up='Y', apply_scale_options='FBX_SCALE_UNITS',
        add_leaf_bones=False, bake_anim=animate, bake_anim_use_all_actions=False,
        bake_anim_use_nla_strips=False, bake_anim_simplify_factor=0.0,
    )


def make_static(directory):
    reset()
    root = bpy.data.objects.new('FixtureRoot', None)
    bpy.context.collection.objects.link(root)
    obj = mesh_object('Wedge', [(0, 0, 0), (2, 0, 0), (0, 1, 0), (0, 0, 3)],
                      [(0, 2, 1), (0, 1, 3), (0, 3, 2), (1, 2, 3)])
    obj.parent = root
    obj.location = (1, 2, 3)
    for name, color in [('Red', (0.8, 0.05, 0.02, 1)), ('Blue', (0.03, 0.1, 0.8, 1))]:
        material = bpy.data.materials.new(name)
        material.diffuse_color = color
        obj.data.materials.append(material)
    obj.data.polygons[1].material_index = 1
    obj.data.polygons[3].material_index = 1
    export(directory, 'StaticWedge.fbx', False)


def make_rig(directory):
    reset()
    armature = bpy.data.armatures.new('HingeSkeleton')
    rig = bpy.data.objects.new('HingeRig', armature)
    bpy.context.collection.objects.link(rig)
    bpy.context.view_layer.objects.active = rig
    rig.select_set(True)
    bpy.ops.object.mode_set(mode='EDIT')
    lower = armature.edit_bones.new('Lower')
    lower.head, lower.tail = (0, 0, 0), (0, 0, 1)
    upper = armature.edit_bones.new('Upper')
    upper.head, upper.tail = (0, 0, 1), (0, 0, 2)
    upper.parent = lower
    upper.use_connect = True
    bpy.ops.object.mode_set(mode='OBJECT')

    obj = mesh_object('HingeStrip', [(-0.25, 0, 0), (0.25, 0, 0), (-0.25, 0, 1),
                                    (0.25, 0, 1), (-0.25, 0, 2), (0.25, 0, 2)],
                      [(0, 1, 3, 2), (2, 3, 5, 4)])
    obj.parent = rig
    for name, outer in [('Lower', [0, 1]), ('Upper', [4, 5])]:
        group = obj.vertex_groups.new(name=name)
        group.add(outer, 1.0, 'REPLACE')
        group.add([2, 3], 0.5, 'REPLACE')
    modifier = obj.modifiers.new('Skin', 'ARMATURE')
    modifier.object = rig
    obj.shape_key_add(name='Basis')
    flare = obj.shape_key_add(name='Flare')
    flare.data[4].co.x -= 0.15
    flare.data[5].co.x += 0.15

    pose = rig.pose.bones['Upper']
    pose.rotation_mode = 'XYZ'
    for frame, angle, weight in [(1, 0, 0), (13, 60, 1), (25, 0, 0)]:
        pose.rotation_euler.x = math.radians(angle)
        pose.keyframe_insert(data_path='rotation_euler', frame=frame)
        flare.value = weight
        flare.keyframe_insert(data_path='value', frame=frame)
    bpy.context.scene.frame_set(1)
    export(directory, 'Hinge.fbx', True)


def inspect_roundtrip(path):
    reset()
    bpy.ops.import_scene.fbx(filepath=str(path), use_image_search=False)
    print(f'ROUNDTRIP {path.name}')
    for obj in sorted(bpy.context.scene.objects, key=lambda item: item.name):
        print(f'  {obj.type} {obj.name} parent={obj.parent.name if obj.parent else "-"} '
              f'dimensions={tuple(round(x, 4) for x in obj.dimensions)}')
        if obj.type == 'MESH':
            shapes = obj.data.shape_keys
            print(f'    vertices={len(obj.data.vertices)} faces={len(obj.data.polygons)} '
                  f'materials={[slot.name for slot in obj.material_slots]} '
                  f'shapes={list(shapes.key_blocks.keys()) if shapes else []}')
        if obj.type == 'ARMATURE':
            print(f'    bones={list(obj.data.bones.keys())}')
    for action in sorted(bpy.data.actions, key=lambda item: item.name):
        print(f'  action {action.name} frames={tuple(action.frame_range)}')


if __name__ == '__main__':
    output = Path(sys.argv[sys.argv.index('--') + 1])
    output.mkdir(parents=True, exist_ok=True)
    make_static(output)
    make_rig(output)
    inspect_roundtrip(output / 'StaticWedge.fbx')
    inspect_roundtrip(output / 'Hinge.fbx')
