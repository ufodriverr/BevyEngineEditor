"""Arena props for Ashen Circle: a broken column, a brazier and a rune obelisk.
Run: blender --background --python props.py -- <out_dir>
Exports one GLB per prop and a preview PNG of all of them."""
import bpy, sys, math, os

out = sys.argv[sys.argv.index("--") + 1]
os.makedirs(out, exist_ok=True)


def reset():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def mat(name, color, rough=0.8, metal=0.0, emit=None, strength=0.0):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Roughness"].default_value = rough
    b.inputs["Metallic"].default_value = metal
    if emit:
        b.inputs["Emission Color"].default_value = (*emit, 1)
        b.inputs["Emission Strength"].default_value = strength
    return m


def assign(obj, m):
    obj.data.materials.clear()
    obj.data.materials.append(m)


def bevel(obj, w=0.03, seg=2):
    mod = obj.modifiers.new("bevel", "BEVEL")
    mod.width = w
    mod.segments = seg
    mod.limit_method = "ANGLE"


def join(objs, name):
    for o in objs:
        bpy.context.view_layer.objects.active = o
        for m in list(o.modifiers):
            bpy.ops.object.modifier_apply(modifier=m.name)
    bpy.ops.object.select_all(action="DESELECT")
    for o in objs:
        o.select_set(True)
    bpy.context.view_layer.objects.active = objs[0]
    bpy.ops.object.join()
    o = bpy.context.active_object
    o.name = name
    bpy.ops.object.shade_smooth_by_angle()
    return o


def export(name):
    bpy.ops.export_scene.gltf(filepath=os.path.join(out, name + ".glb"), export_format="GLB", export_apply=True)


# ---------------------------------------------------------------- column
def column():
    stone = mat("AshStone", (0.42, 0.38, 0.35), 0.85)
    dark = mat("AshStoneDark", (0.25, 0.22, 0.21), 0.9)
    parts = []
    bpy.ops.mesh.primitive_cube_add(size=1, location=(0, 0, 0.2))
    base = bpy.context.active_object
    base.scale = (1.3, 1.3, 0.4)
    bevel(base, 0.05)
    assign(base, dark)
    parts.append(base)
    bpy.ops.mesh.primitive_cylinder_add(vertices=16, radius=0.55, depth=0.2, location=(0, 0, 0.5))
    ring = bpy.context.active_object
    assign(ring, stone)
    parts.append(ring)
    # fluted shaft: cylinder with 12 grooves via boolean-free alternating scale
    bpy.ops.mesh.primitive_cylinder_add(vertices=24, radius=0.45, depth=3.0, location=(0, 0, 2.1))
    shaft = bpy.context.active_object
    me = shaft.data
    for i, v in enumerate(me.vertices):
        ang = math.atan2(v.co.y, v.co.x)
        k = 0.92 if (round((ang + math.pi) / (2 * math.pi) * 24) % 2) else 1.0
        v.co.x *= k
        v.co.y *= k
    assign(shaft, stone)
    parts.append(shaft)
    # broken top: tilted chunk
    bpy.ops.mesh.primitive_cylinder_add(vertices=24, radius=0.45, depth=0.5, location=(0.05, 0, 3.75))
    top = bpy.context.active_object
    top.rotation_euler = (0.25, 0.15, 0)
    assign(top, dark)
    parts.append(top)
    o = join(parts, "Column")
    return o


# ---------------------------------------------------------------- brazier
def brazier():
    iron = mat("BlackIron", (0.08, 0.07, 0.07), 0.45, 0.9)
    coal = mat("Embers", (0.3, 0.05, 0.0), 0.6, 0.0, (1.0, 0.35, 0.05), 6.0)
    parts = []
    for i in range(3):
        a = i * 2 * math.pi / 3
        bpy.ops.mesh.primitive_cylinder_add(vertices=8, radius=0.05, depth=1.1, location=(0.25 * math.cos(a), 0.25 * math.sin(a), 0.5))
        leg = bpy.context.active_object
        leg.rotation_euler = (0.25 * math.sin(a), -0.25 * math.cos(a), 0)
        assign(leg, iron)
        parts.append(leg)
    bpy.ops.mesh.primitive_uv_sphere_add(segments=20, ring_count=10, radius=0.5, location=(0, 0, 1.15))
    bowl = bpy.context.active_object
    bowl.scale = (1, 1, 0.5)
    # cut top half off
    me = bowl.data
    import bmesh
    bm = bmesh.new()
    bm.from_mesh(me)
    geom = [v for v in bm.verts if v.co.z > 0.05]
    bmesh.ops.delete(bm, geom=geom, context="VERTS")
    bm.to_mesh(me)
    bm.free()
    sol = bowl.modifiers.new("solid", "SOLIDIFY")
    sol.thickness = 0.04
    assign(bowl, iron)
    parts.append(bowl)
    bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=1, radius=0.38, location=(0, 0, 1.15))
    c = bpy.context.active_object
    c.scale = (1, 1, 0.3)
    assign(c, coal)
    parts.append(c)
    bpy.ops.mesh.primitive_torus_add(major_radius=0.5, minor_radius=0.04, location=(0, 0, 1.17))
    rim = bpy.context.active_object
    assign(rim, iron)
    parts.append(rim)
    return join(parts, "Brazier")


# ---------------------------------------------------------------- obelisk
def obelisk():
    stone = mat("Basalt", (0.12, 0.12, 0.15), 0.6)
    glow = mat("RuneGlow", (0.1, 0.5, 0.6), 0.4, 0.0, (0.2, 0.9, 1.0), 5.0)
    parts = []
    bpy.ops.mesh.primitive_cone_add(vertices=4, radius1=0.6, radius2=0.25, depth=2.6, location=(0, 0, 1.3))
    o = bpy.context.active_object
    o.rotation_euler = (0, 0, math.pi / 4)
    bevel(o, 0.04)
    assign(o, stone)
    parts.append(o)
    bpy.ops.mesh.primitive_cone_add(vertices=4, radius1=0.26, radius2=0.0, depth=0.5, location=(0, 0, 2.85))
    t = bpy.context.active_object
    t.rotation_euler = (0, 0, math.pi / 4)
    assign(t, glow)
    parts.append(t)
    for i in range(4):
        a = i * math.pi / 2
        z = 1.0 + 0.35 * i
        bpy.ops.mesh.primitive_cube_add(size=1, location=(0.0, 0.0, z))
        r = bpy.context.active_object
        r.scale = (0.08, 0.95 - 0.18 * i, 0.08)
        r.rotation_euler = (0, 0, a)
        assign(r, glow)
        parts.append(r)
    return join(parts, "Obelisk")


for fn, name in ((column, "column"), (brazier, "brazier"), (obelisk, "obelisk")):
    reset()
    fn()
    export(name)

# preview of all three
reset()
for i, name in enumerate(("column", "brazier", "obelisk")):
    bpy.ops.import_scene.gltf(filepath=os.path.join(out, name + ".glb"))
    for o in bpy.context.selected_objects:
        o.location.x += (i - 1) * 2.5
bpy.ops.object.camera_add(location=(0, -9, 3.5), rotation=(math.radians(80), 0, 0))
bpy.context.scene.camera = bpy.context.active_object
bpy.ops.object.light_add(type="SUN", location=(3, -3, 6))
bpy.context.active_object.data.energy = 3
w = bpy.data.worlds.new("w")
w.use_nodes = True
w.node_tree.nodes["Background"].inputs[0].default_value = (0.2, 0.2, 0.25, 1)
bpy.context.scene.world = w
bpy.context.scene.render.engine = "BLENDER_EEVEE"
bpy.context.scene.render.resolution_x = 800
bpy.context.scene.render.resolution_y = 450
bpy.context.scene.render.filepath = os.path.join(out, "..", "..", "_blender", "props_preview.png")
bpy.ops.render.render(write_still=True)
