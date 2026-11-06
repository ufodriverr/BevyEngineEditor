"""Build the Cinder Pit arena through the editor API and save it as the Arena prefab
plus three per-class scenes (scenes/arena_<class>.scn.ron)."""
import math, sys
from build_lib import B, one, script, rgba, srgba

A = "Arena"
one("new_scene")
tree = one("scene_tree")
print([e["name"] for e in tree["entities"]])

b = B()
b.spawn("empty", A, (0, 0, 0))
b.add("delete", {"entity": "Ground"})
for n in ("Environment", "Sun", "Main Camera"):
    b.add("reparent", {"entity": n, "parent": A})
b.comp(f"{A}/Environment", "Environment", {"clear_color": srgba(0.02, 0.015, 0.02), "ambient_color": rgba(1.0, 0.75, 0.6),
                                           "ambient_brightness": 90.0})
b.add("set_transform", {"entity": f"{A}/Sun", "rotation": [-55, 35, 0]})
b.comp(f"{A}/Sun", "DirectionalLight", {"illuminance": 2200.0, "color": rgba(0.55, 0.62, 0.9), "shadow_maps_enabled": True})
cam = f"{A}/Main Camera"
b.add("set_transform", {"entity": cam, "position": [0, 13, 9], "look_at": [0, 0, 0]})
b.comp(cam, "GameCamera", {"fov_degrees": 50.0})
b.comp(cam, "FollowTarget", {"target": "Player", "offset": [0.0, 13.0, 9.0], "smoothing": 6.0, "look_at": True})
b.comp(cam, "CameraEffects", {"bloom_intensity": 0.32, "fog": "Linear", "fog_color": srgba(0.08, 0.04, 0.03),
                              "fog_start": 22.0, "fog_end": 55.0, "tonemapping": "AgX"})
b.run("base")

# ---------------------------------------------------------------- floor
b = B()
b.spawn("plane", "Rune Floor", (0, 0, 0), parent=A)
b.comp(f"{A}/Rune Floor", "MeshPrimitive", {"Plane": {"size": [34.0, 34.0]}})
b.comp(f"{A}/Rune Floor", "ShaderMaterial", {"shader": "shaders/rune_floor.wgsl", "color": rgba(0.33, 0.29, 0.26),
                                             "secondary_color": rgba(1.0, 0.38, 0.06), "roughness": 0.85})
b.comp(f"{A}/Rune Floor", "Collider3d", {"shape": "Auto", "friction": 0.4})
# dark ground beyond the walls so the gates do not open onto nothing
b.spawn("plane", "Outer Ground", (0, -0.05, 0), parent=A, color=[0.05, 0.04, 0.04])
b.comp(f"{A}/Outer Ground", "MeshPrimitive", {"Plane": {"size": [90.0, 90.0]}})
b.run("floor")

# ---------------------------------------------------------------- walls with four gates
b = B()
b.spawn("empty", "Walls", (0, 0, 0), parent=A)
W = f"{A}/Walls"
H, T, HALF, GAP = 3.6, 1.0, 15.5, 2.2
seg_len = (HALF + T / 2) - GAP
seg_c = GAP + seg_len / 2
for side, (axis, sign) in {"N": ("z", -1), "S": ("z", 1), "E": ("x", 1), "W": ("x", -1)}.items():
    for k, s2 in (("a", -1), ("b", 1)):
        name = f"Wall {side}{k}"
        if axis == "z":
            pos, size = (s2 * seg_c, H / 2, sign * HALF), [seg_len, H, T]
        else:
            pos, size = (sign * HALF, H / 2, s2 * seg_c), [T, H, seg_len]
        b.spawn("cube", name, pos, parent=W)
        b.comp(f"{W}/{name}", "MeshPrimitive", {"Cube": {"size": size}})
        b.mat(f"{W}/{name}", asset="materials/ash_wall.material.ron")
        b.comp(f"{W}/{name}", "Collider3d", {"shape": "Auto"})
        # crenellations
        for i in range(5):
            off = (i - 2) * seg_len / 5
            cpos = (pos[0] + off, H + 0.3, pos[2]) if axis == "z" else (pos[0], H + 0.3, pos[2] + off)
            cn = f"Merlon {side}{k}{i}"
            b.spawn("cube", cn, cpos, parent=W, scale=(1.0, 0.6, 1.0))
            b.mat(f"{W}/{cn}", asset="materials/ash_wall.material.ron")
    # gate: lintel, glowing portal behind, two obelisks, spawner
    gx, gz = (0, sign * HALF) if axis == "z" else (sign * HALF, 0)
    lin = f"Lintel {side}"
    b.spawn("cube", lin, (gx, H + 0.4, gz), parent=W)
    b.comp(f"{W}/{lin}", "MeshPrimitive", {"Cube": {"size": [2 * GAP + 0.6, 0.8, T + 0.2] if axis == "z" else [T + 0.2, 0.8, 2 * GAP + 0.6]}})
    b.mat(f"{W}/{lin}", asset="materials/ash_wall.material.ron")
    por = f"Portal {side}"
    px, pz = (gx, gz + sign * 1.2) if axis == "z" else (gx + sign * 1.2, gz)
    b.spawn("cube", por, (px, H / 2, pz), parent=W)
    b.comp(f"{W}/{por}", "MeshPrimitive", {"Cube": {"size": [2 * GAP, H, 0.3] if axis == "z" else [0.3, H, 2 * GAP]}})
    b.mat(f"{W}/{por}", asset="materials/ember_glow.material.ron")
    for j, s3 in enumerate((-1, 1)):
        on = f"Obelisk {side}{j}"
        ox, oz = (gx + s3 * (GAP + 0.9), gz - sign * 1.1) if axis == "z" else (gx - sign * 1.1, gz + s3 * (GAP + 0.9))
        b.spawn("model", on, (ox, 0, oz), parent=W, path="models/obelisk.glb", rot=(0, 45, 0))
        b.comp(f"{W}/{on}", "Collider3d", {"shape": {"Box": {"size": [1.0, 2.6, 1.0]}}, "offset": [0.0, 1.3, 0.0]})
    gate = f"Gate {side}"
    gpx, gpz = (gx, gz - sign * 1.8) if axis == "z" else (gx - sign * 1.8, gz)
    b.spawn("empty", gate, (gpx, 1.6, gpz), parent=A)
    b.comp(f"{A}/{gate}", "Spawner", {"prefab": "", "count": 0, "interval": 0.01, "lifetime": 0.0, "random_radius": 0.8,
                                       "spawn_on_start": True})
    pl = f"Portal Light {side}"
    b.spawn("point_light", pl, (gpx, 2.0, gpz), parent=W)
    b.comp(f"{W}/{pl}", "PointLight", {"color": rgba(1.0, 0.35, 0.08), "intensity": 120000.0, "range": 9.0})
b.run("walls")

# ---------------------------------------------------------------- pillars, braziers, props
b = B()
b.spawn("empty", "Props", (0, 0, 0), parent=A)
P = f"{A}/Props"
for i in range(8):
    a = math.radians(22.5 + 45 * i)
    r = 9.5
    n = f"Column {i}"
    b.spawn("model", n, (math.cos(a) * r, 0, math.sin(a) * r), parent=P, path="models/column.glb", rot=(0, i * 37 % 360, 0))
    b.comp(f"{P}/{n}", "Collider3d", {"shape": {"Cylinder": {"radius": 0.65, "height": 4.0}}, "offset": [0.0, 2.0, 0.0]})
for i, (x, z) in enumerate(((-12.5, -12.5), (12.5, -12.5), (12.5, 12.5), (-12.5, 12.5))):
    n = f"Brazier {i}"
    b.spawn("model", n, (x, 0, z), parent=P, path="models/brazier.glb", scale=1.3)
    b.comp(f"{P}/{n}", "Collider3d", {"shape": {"Cylinder": {"radius": 0.5, "height": 1.6}}, "offset": [0.0, 0.8, 0.0]})
    b.spawn("empty", f"Fire {i}", (x, 1.6, z), parent=P)
    b.comp(f"{P}/Fire {i}", "ParticleEmitter", {"emitting": True, "rate": 70.0, "lifetime": 0.7, "speed": 1.6, "spread_degrees": 18.0,
                                                "gravity": [0.0, 1.5, 0.0], "start_size": 0.35, "end_size": 0.05,
                                                "start_color": srgba(1.0, 0.6, 0.15), "end_color": srgba(1.0, 0.1, 0.0, 0.0),
                                                "intensity": 3.0, "shape": {"Disc": {"radius": 0.3}}})
    b.spawn("empty", f"Smoke {i}", (x, 2.4, z), parent=P)
    b.comp(f"{P}/Smoke {i}", "ParticleEmitter", {"emitting": True, "rate": 8.0, "lifetime": 3.0, "speed": 0.8, "spread_degrees": 12.0,
                                                 "gravity": [0.0, 0.4, 0.0], "start_size": 0.4, "end_size": 1.4, "blend": "Alpha",
                                                 "start_color": srgba(0.15, 0.13, 0.12, 0.5), "end_color": srgba(0.1, 0.1, 0.1, 0.0),
                                                 "intensity": 1.0})
    b.spawn("point_light", f"Fire Light {i}", (x, 2.6, z), parent=P)
    b.comp(f"{P}/Fire Light {i}", "PointLight", {"color": rgba(1.0, 0.55, 0.2), "intensity": 450000.0, "range": 16.0,
                                                  "shadow_maps_enabled": i < 2})
# crates (light, dynamic: they get knocked around) and rubble (static)
crates = [(-13.2, -6, 0), (-13.0, -4.8, 20), (-12.0, -5.6, 45), (13.0, 5, 10), (12.9, 6.2, 70), (6, 13.2, 30), (-6.5, 13.0, 5)]
for i, (x, z, rot) in enumerate(crates):
    n = f"Crate {i}"
    b.spawn("cube", n, (x, 0.45, z), parent=P, rot=(0, rot, 0), scale=0.9)
    b.mat(f"{P}/{n}", asset="materials/charred_wood.material.ron")
    b.comp(f"{P}/{n}", "RigidBody3d", {"kind": "Dynamic", "mass": 3.0, "linear_damping": 0.8, "angular_damping": 0.8})
    b.comp(f"{P}/{n}", "Collider3d", {"shape": "Auto", "friction": 0.6})
for i in range(10):
    a = i * 2.39996
    r = 13.6 - (i % 3) * 0.5
    n = f"Rubble {i}"
    b.spawn("cube", n, (math.cos(a) * r, 0.15, math.sin(a) * r), parent=P, rot=(i * 17 % 30, i * 41 % 360, i * 13 % 25),
            scale=(0.5 + (i % 3) * 0.2, 0.35, 0.4 + (i % 2) * 0.3))
    b.mat(f"{P}/{n}", asset="materials/ash_wall.material.ron")
# central dais ring of low stones around the rune circle (visual only)
for i in range(12):
    a = math.radians(i * 30)
    n = f"Ring Stone {i}"
    b.spawn("cylinder", n, (math.cos(a) * 6.6, 0.08, math.sin(a) * 6.6), parent=P, scale=(0.35, 0.16, 0.35))
    b.mat(f"{P}/{n}", color=[0.18, 0.16, 0.15], emissive=[1.0, 0.35, 0.06], emissive_strength=0.6, roughness=0.6)
b.run("props")

# ---------------------------------------------------------------- HUD + director
b = B()
b.spawn("empty", "HUD", (0, 0, 0), parent=A)
HUD = f"{A}/HUD"
huds = [
    ("HUD HP", "TopLeft", [16, 14], 22, (1.0, 0.45, 0.4)),
    ("HUD MP", "TopLeft", [16, 42], 22, (0.45, 0.65, 1.0)),
    ("HUD Class", "TopLeft", [16, 72], 18, (1.0, 0.8, 0.45)),
    ("HUD Wave", "TopCenter", [0, 14], 24, (1.0, 0.85, 0.6)),
    ("HUD Boss", "TopCenter", [0, 48], 20, (1.0, 0.45, 0.15)),
    ("HUD Banner", "Center", [0, -60], 44, (1.0, 0.8, 0.35)),
    ("HUD Damage", "Center", [0, 60], 30, (1.0, 0.25, 0.2)),
    ("HUD Abilities", "BottomCenter", [0, 46], 20, (0.9, 0.95, 1.0)),
    ("HUD Gear", "TopRight", [16, 14], 15, (0.85, 0.85, 0.75)),
    ("HUD Bag", "TopRight", [16, 140], 15, (0.75, 0.85, 1.0)),
    ("HUD Hint", "BottomLeft", [16, 14], 14, (0.6, 0.6, 0.6)),
]
for name, anchor, off, size, col in huds:
    b.spawn("empty", name, (0, 0, 0), parent=HUD)
    b.comp(f"{HUD}/{name}", "HudText", {"text": "", "anchor": anchor, "offset": off, "font_size": float(size), "color": rgba(*col)})
b.comp(f"{HUD}/HUD Hint", "HudText", {"text": "WASD move   Space/J attack   Q/K + E/L abilities   I bag   1-4 equip   Esc hall"})
b.spawn("empty", "Director", (0, 0, 0), parent=A)
b.comp(f"{A}/Director", "Script", script("scripts/director.rhai", waves=5))
b.spawn("empty", "Ambience", (0, 0, 0), parent=A)
b.run("hud")

one("focus", {"entity": A})
one("save_scene", {"path": "scenes/arena_dev"})
print(one("info")["scene_entities"])
