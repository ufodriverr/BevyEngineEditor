# Blender headless: builds the island's rock and tree models and exports GLBs.
#   blender --background --python tools/make_models.py -- <assets/models dir> <preview png>
import bpy, bmesh, sys, math, random, os

argv = sys.argv[sys.argv.index("--") + 1:]
out_dir, preview = argv[0], argv[1]
random.seed(7)

def clear():
    bpy.ops.object.select_all(action="SELECT")
    bpy.ops.object.delete()
    for m in list(bpy.data.meshes):
        bpy.data.meshes.remove(m)
    for m in list(bpy.data.materials):
        bpy.data.materials.remove(m)

def mat(name, rgb, rough=0.8):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*rgb, 1.0)
    b.inputs["Roughness"].default_value = rough
    return m

def jitter(obj, amount):
    for v in obj.data.vertices:
        n = v.co.normalized()
        v.co += n * random.uniform(-amount, amount)

def flat(obj):
    for p in obj.data.polygons:
        p.use_smooth = False

def export(name, objs):
    bpy.ops.object.select_all(action="DESELECT")
    for o in objs:
        o.select_set(True)
    bpy.context.view_layer.objects.active = objs[0]
    bpy.ops.export_scene.gltf(filepath=os.path.join(out_dir, name + ".glb"), export_format="GLB", use_selection=True)

# ---- rock -------------------------------------------------------------
clear()
bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=2, radius=1.0, location=(0, 0, 0.45))
rock = bpy.context.active_object
rock.name = "Rock"
jitter(rock, 0.18)
rock.scale = (1.3, 1.0, 0.8)
bpy.ops.object.transform_apply(scale=True)
flat(rock)
rock.data.materials.append(mat("RockGrey", (0.42, 0.41, 0.39), 0.9))
export("rock", [rock])

# ---- tree (trunk + three leaf blobs) -----------------------------------
clear()
bpy.ops.mesh.primitive_cylinder_add(vertices=8, radius=0.22, depth=2.6, location=(0, 0, 1.3))
trunk = bpy.context.active_object
trunk.name = "Trunk"
trunk.data.materials.append(mat("Bark", (0.36, 0.24, 0.14)))
flat(trunk)
leaves = []
for (x, z, y, r) in [(0, 3.0, 0, 1.25), (0.55, 2.55, 0.3, 0.85), (-0.5, 2.6, -0.35, 0.9)]:
    bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=1, radius=r, location=(x, y, z))
    l = bpy.context.active_object
    jitter(l, 0.12)
    flat(l)
    leaves.append(l)
bpy.ops.object.select_all(action="DESELECT")
for l in leaves:
    l.select_set(True)
bpy.context.view_layer.objects.active = leaves[0]
bpy.ops.object.join()
crown = bpy.context.active_object
crown.name = "Crown"
crown.data.materials.append(mat("Leaves", (0.22, 0.52, 0.2)))
export("tree", [trunk, crown])

# ---- preview: both side by side -----------------------------------------
bpy.ops.import_scene.gltf(filepath=os.path.join(out_dir, "rock.glb"))
for o in bpy.context.selected_objects:
    o.location.x += 3.0
cam_data = bpy.data.cameras.new("Cam")
cam = bpy.data.objects.new("Cam", cam_data)
bpy.context.scene.collection.objects.link(cam)
cam.location = (1.5, -9.0, 3.0)
cam.rotation_euler = (math.radians(80), 0, 0)
bpy.context.scene.camera = cam
sun = bpy.data.objects.new("Sun", bpy.data.lights.new("Sun", "SUN"))
sun.rotation_euler = (math.radians(50), 0, math.radians(30))
bpy.context.scene.collection.objects.link(sun)
bpy.context.scene.render.engine = "BLENDER_EEVEE_NEXT" if "BLENDER_EEVEE_NEXT" in [e.identifier for e in bpy.types.RenderSettings.bl_rna.properties["engine"].enum_items] else "BLENDER_EEVEE"
bpy.context.scene.render.resolution_x = 640
bpy.context.scene.render.resolution_y = 400
bpy.context.scene.render.filepath = preview
bpy.ops.render.render(write_still=True)
