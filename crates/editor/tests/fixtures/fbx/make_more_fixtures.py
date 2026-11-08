"""Extra FBX fixtures for the editor's model_import tests. Blender background, out dir after --."""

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


def export(path, animate, all_actions=False, embed=False):
    bpy.ops.export_scene.fbx(
        filepath=str(path), object_types={'EMPTY', 'MESH', 'ARMATURE'},
        axis_forward='-Z', axis_up='Y', apply_scale_options='FBX_SCALE_UNITS',
        add_leaf_bones=False, bake_anim=animate, bake_anim_use_all_actions=all_actions,
        bake_anim_use_nla_strips=False, bake_anim_force_startend_keying=True,
        bake_anim_simplify_factor=0.0,
        path_mode='COPY' if embed else 'AUTO', embed_textures=embed,
    )


def make_textured(directory):
    reset()
    image = bpy.data.images.new('Checker', 2, 2, alpha=False)
    # Red, green / blue, white.
    image.pixels = [1, 0, 0, 1, 0, 1, 0, 1, 0, 0, 1, 1, 1, 1, 1, 1]
    image.filepath_raw = str(directory / 'Checker.png')
    image.file_format = 'PNG'
    image.save()

    mesh = bpy.data.meshes.new('QuadGeometry')
    mesh.from_pydata([(-1, -1, 0), (1, -1, 0), (1, 1, 0), (-1, 1, 0)], [], [(0, 1, 2, 3)])
    mesh.update()
    uv = mesh.uv_layers.new(name='UVMap')
    for i, co in enumerate(((0, 0), (1, 0), (1, 1), (0, 1))):
        uv.data[i].uv = co
    obj = bpy.data.objects.new('TexturedQuad', mesh)
    bpy.context.collection.objects.link(obj)

    material = bpy.data.materials.new('Checkered')
    material.use_nodes = True
    nodes = material.node_tree.nodes
    bsdf = nodes.get('Principled BSDF')
    tex = nodes.new('ShaderNodeTexImage')
    tex.image = image
    material.node_tree.links.new(tex.outputs['Color'], bsdf.inputs['Base Color'])
    mesh.materials.append(material)
    export(directory / 'TexturedQuad.fbx', False, embed=True)


def make_two_takes(directory):
    reset()
    armature = bpy.data.armatures.new('Skeleton')
    rig = bpy.data.objects.new('Rig', armature)
    bpy.context.collection.objects.link(rig)
    bpy.context.view_layer.objects.active = rig
    rig.select_set(True)
    bpy.ops.object.mode_set(mode='EDIT')
    bone = armature.edit_bones.new('Bone')
    bone.head, bone.tail = (0, 0, 0), (0, 0, 1)
    bpy.ops.object.mode_set(mode='OBJECT')

    mesh = bpy.data.meshes.new('BlockGeometry')
    mesh.from_pydata([(-0.2, -0.2, 0), (0.2, -0.2, 0), (0.2, 0.2, 0), (-0.2, 0.2, 0),
                      (-0.2, -0.2, 1), (0.2, -0.2, 1), (0.2, 0.2, 1), (-0.2, 0.2, 1)], [],
                     [(0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7)])
    mesh.update()
    obj = bpy.data.objects.new('Block', mesh)
    bpy.context.collection.objects.link(obj)
    obj.parent = rig
    group = obj.vertex_groups.new(name='Bone')
    group.add(list(range(8)), 1.0, 'REPLACE')
    modifier = obj.modifiers.new('Skin', 'ARMATURE')
    modifier.object = rig

    rig.animation_data_create()
    pose = rig.pose.bones['Bone']
    for name, frames in [('Idle', [(1, 0.0), (25, 0.0)]), ('Run', [(1, 0.0), (13, 1.0), (25, 0.0)])]:
        action = bpy.data.actions.new(name)
        action.use_fake_user = True
        rig.animation_data.action = action
        for frame, z in frames:
            pose.location = (0.0, z, 0.0)
            pose.keyframe_insert(data_path='location', frame=frame)
    rig.animation_data.action = None
    pose.location = (0, 0, 0)
    bpy.context.scene.frame_set(1)
    export(directory / 'TwoTakes.fbx', True, all_actions=True)


def inspect(path):
    reset()
    bpy.ops.import_scene.fbx(filepath=str(path), use_image_search=False)
    print(f'ROUNDTRIP {path.name}')
    for obj in sorted(bpy.context.scene.objects, key=lambda item: item.name):
        print(f'  {obj.type} {obj.name} parent={obj.parent.name if obj.parent else "-"}')
    for action in sorted(bpy.data.actions, key=lambda item: item.name):
        print(f'  action {action.name} frames={tuple(action.frame_range)}')
    for image in bpy.data.images:
        print(f'  image {image.name} packed={image.packed_file is not None} size={tuple(image.size)}')


if __name__ == '__main__':
    out = Path(sys.argv[sys.argv.index('--') + 1])
    out.mkdir(parents=True, exist_ok=True)
    make_textured(out)
    make_two_takes(out)
    inspect(out / 'TexturedQuad.fbx')
    inspect(out / 'TwoTakes.fbx')
