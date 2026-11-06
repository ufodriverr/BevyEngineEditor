"""Build every prefab of Ashen Circle through the editor API, in a scratch scene.
python build_prefabs.py [names...]   (default: all)"""
import sys
from build_lib import B, one, script, rgba, srgba

ONLY = set(sys.argv[1:])


def want(n):
    return not ONLY or n in ONLY


def finish(root):
    r = one("create_prefab", {"entity": root})
    print("  prefab", r and r["path"])
    if r:
        one("delete", {"entity": r["instance"]["id"]})


def emitter(**kw):
    v = {"emitting": False, "rate": 150.0, "lifetime": 0.35, "lifetime_random": 0.3, "speed": 4.0, "speed_random": 0.5,
         "spread_degrees": 180.0, "gravity": [0.0, -6.0, 0.0], "start_size": 0.12, "end_size": 0.02,
         "start_color": srgba(1.0, 0.8, 0.3), "end_color": srgba(1.0, 0.2, 0.05, 0.0), "intensity": 3.0,
         "max_particles": 300}
    v.update(kw)
    return v


SPAWNER_OFF = {"prefab": "", "count": 0, "interval": 0.01, "lifetime": 2.0, "spawn_on_start": True}

one("new_scene")

# ------------------------------------------------------------------ shots
SHOTS = {
    # name: (color, size, damage, radius, knock, trail color, slow)
    "Shot_Ember": ((1.0, 0.45, 0.08), 0.2, 18.0, 0.8, 3.0, (1.0, 0.5, 0.1), 0.0),
    "Shot_Thorn": ((0.45, 1.0, 0.3), 0.13, 13.0, 0.7, 2.0, (0.5, 1.0, 0.3), 0.0),
    "Shot_Spit": ((0.75, 0.9, 0.1), 0.2, 10.0, 0.7, 4.0, (0.6, 0.8, 0.1), 0.0),
    "Shot_Cinder": ((1.0, 0.25, 0.05), 0.28, 14.0, 0.8, 5.0, (1.0, 0.3, 0.05), 0.0),
}
for name, (col, size, dmg, radius, knock, trail, slow) in SHOTS.items():
    if not want(name):
        continue
    b = B()
    b.spawn("empty", name, (0, 0, 0))
    b.comp(name, "Script", script("scripts/shot.rhai", damage=dmg, radius=radius, knockback=knock, slow=slow))
    b.spawn("sphere", "Core", (0, 1.0, 0), parent=name, scale=size * 2)
    b.mat(f"{name}/Core", color=list(col), emissive=list(col), emissive_strength=8.0, unlit=True)
    b.spawn("empty", "Trail", (0, 1.0, 0), parent=name)
    b.comp(f"{name}/Trail", "ParticleEmitter", emitter(emitting=True, rate=70.0, lifetime=0.3, speed=0.3, gravity=[0, 0.5, 0],
                                                        start_size=size * 1.2, end_size=0.0, start_color=srgba(*trail),
                                                        end_color=srgba(trail[0], trail[1] * 0.3, 0.0, 0.0), intensity=2.5))
    b.run(name)
    finish(name)

# ------------------------------------------------------------------ loot
LOOT = {"Loot_Health": ("sphere", (0.9, 0.12, 0.15), 0.32), "Loot_Mana": ("sphere", (0.15, 0.4, 1.0), 0.32),
        "Loot_Gear": ("cube", (1.0, 0.85, 0.2), 0.42)}
for name, (kind, col, size) in LOOT.items():
    if not want(name):
        continue
    b = B()
    b.spawn("empty", name, (0, 0, 0))
    b.comp(name, "Script", script("scripts/loot.rhai"))
    b.spawn(kind, "Gem", (0, 0.1, 0), parent=name, scale=size * (1.0 if kind == "cube" else 2.0),
            rot=(45, 0, 45) if kind == "cube" else None)
    b.comp(f"{name}/Gem", "ShaderMaterial", {"shader": "shaders/pickup.wgsl", "color": rgba(*col),
                                             "secondary_color": rgba(1.0, 0.9, 0.6), "cast_shadows": False})
    b.spawn("point_light", "Glow", (0, 0.5, 0), parent=name, color=list(col))
    b.comp(f"{name}/Glow", "PointLight", {"intensity": 30000.0, "range": 4.0, "shadow_maps_enabled": False})
    b.run(name)
    finish(name)

# ------------------------------------------------------------------ enemies


def enemy_root(b, name, kind, mesh_kind, y, scale, body_col, mass, telegraph_radius=None, edge=(1.0, 0.35, 0.05)):
    b.spawn(mesh_kind, name, (0, y, 0), scale=scale)
    b.comp(name, "ShaderMaterial", {"shader": "shaders/enemy.wgsl", "color": rgba(*body_col), "secondary_color": rgba(*edge),
                                    "roughness": 0.7})
    b.comp(name, "RigidBody3d", {"kind": "Dynamic", "mass": mass, "lock_rotation": [True, True, True], "linear_damping": 1.5,
                                 "can_sleep": False})
    b.comp(name, "Collider3d", {"shape": "Auto", "friction": 0.1})
    b.comp(name, "Script", script("scripts/enemy.rhai", kind=kind))
    b.comp(name, "Spawner", SPAWNER_OFF)
    if telegraph_radius:
        b.comp(name, "ParticleEmitter", emitter(rate=400.0, shape={"Disc": {"radius": telegraph_radius}}, spread_degrees=5.0, speed=1.5,
                                                gravity=[0, 0, 0], lifetime=0.5, start_size=0.25, end_size=0.05,
                                                start_color=srgba(1.0, 0.15, 0.05), end_color=srgba(1.0, 0.0, 0.0, 0.0),
                                                max_particles=800))
    else:
        b.comp(name, "ParticleEmitter", emitter())


def eyes(b, parent, z, y, dx, size=0.09, col=(1.0, 0.85, 0.2)):
    for i, sx in enumerate((-1, 1)):
        n = f"Eye{i}"
        b.spawn("sphere", n, (sx * dx, y, z), parent=parent, scale=size * 2)
        b.mat(f"{parent}/{n}", color=list(col), emissive=list(col), emissive_strength=12.0, unlit=True)


if want("Enemy_Ashling"):
    n = "Enemy_Ashling"
    b = B()
    enemy_root(b, n, "ashling", "capsule", 0.75, None, (0.22, 0.07, 0.06), 1.0)
    b.comp(n, "MeshPrimitive", {"Capsule": {"radius": 0.35, "length": 0.7}})
    eyes(b, n, -0.3, 0.2, 0.12)
    for i, sx in enumerate((-1, 1)):
        b.spawn("cone", f"Horn{i}", (sx * 0.2, 0.55, -0.05), parent=n, rot=(-20, 0, sx * -25), scale=(0.12, 0.35, 0.12))
        b.mat(f"{n}/Horn{i}", color=[0.1, 0.05, 0.04], roughness=0.4)
    b.run(n)
    finish(n)

if want("Enemy_Spitter"):
    n = "Enemy_Spitter"
    b = B()
    enemy_root(b, n, "spitter", "sphere", 0.6, None, (0.3, 0.32, 0.08), 1.5, edge=(0.8, 1.0, 0.1))
    b.comp(n, "MeshPrimitive", {"Sphere": {"radius": 0.55}})
    eyes(b, n, -0.42, 0.25, 0.18, 0.07, (0.8, 1.0, 0.2))
    b.spawn("cone", "Maw", (0, 0.0, -0.55), parent=n, rot=(-90, 0, 0), scale=(0.35, 0.4, 0.35))
    b.mat(f"{n}/Maw", color=[0.15, 0.2, 0.02], emissive=[0.6, 0.9, 0.1], emissive_strength=3.0)
    for i, (x, z) in enumerate(((-0.35, 0.3), (0.35, 0.3), (0.0, 0.45))):
        b.spawn("sphere", f"Sac{i}", (x, 0.35, z), parent=n, scale=0.32)
        b.mat(f"{n}/Sac{i}", color=[0.6, 0.9, 0.1], emissive=[0.6, 0.9, 0.1], emissive_strength=4.0)
    b.run(n)
    finish(n)

if want("Enemy_Brute"):
    n = "Enemy_Brute"
    b = B()
    enemy_root(b, n, "brute", "cube", 1.1, None, (0.28, 0.24, 0.22), 8.0, telegraph_radius=3.4, edge=(1.0, 0.4, 0.05))
    b.comp(n, "MeshPrimitive", {"Cube": {"size": [1.5, 2.2, 1.1]}})
    b.spawn("sphere", "Head", (0, 1.3, -0.25), parent=n, scale=0.75)
    b.mat(f"{n}/Head", color=[0.2, 0.17, 0.15], roughness=0.8)
    eyes(b, f"{n}/Head", -0.4, 0.05, 0.15, 0.12, (1.0, 0.4, 0.05))
    for i, sx in enumerate((-1, 1)):
        b.spawn("cube", f"Arm{i}", (sx * 1.0, -0.1, -0.1), parent=n, scale=(0.5, 1.8, 0.55), rot=(15, 0, sx * 8))
        b.mat(f"{n}/Arm{i}", color=[0.25, 0.2, 0.18], roughness=0.8)
        b.spawn("cone", f"Spike{i}", (sx * 0.7, 1.25, 0.1), parent=n, scale=(0.3, 0.6, 0.3), rot=(0, 0, sx * -30))
        b.mat(f"{n}/Spike{i}", color=[1.0, 0.4, 0.05], emissive=[1.0, 0.35, 0.05], emissive_strength=4.0)
    b.run(n)
    finish(n)

if want("Enemy_Tyrant"):
    n = "Enemy_Tyrant"
    b = B()
    enemy_root(b, n, "tyrant", "cylinder", 1.4, None, (0.18, 0.1, 0.08), 25.0, telegraph_radius=4.2, edge=(1.0, 0.3, 0.02))
    b.comp(n, "MeshPrimitive", {"Cylinder": {"radius": 1.1, "height": 2.8}})
    b.spawn("sphere", "Head", (0, 1.9, 0), parent=n, scale=1.3)
    b.mat(f"{n}/Head", color=[0.1, 0.06, 0.05], roughness=0.5)
    eyes(b, f"{n}/Head", -0.42, 0.08, 0.2, 0.1, (1.0, 0.6, 0.1))
    for i in range(7):
        import math
        a = i / 7 * 2 * math.pi
        b.spawn("cone", f"Crown{i}", (math.cos(a) * 0.55, 2.55, math.sin(a) * 0.55), parent=n, scale=(0.22, 0.7, 0.22),
                rot=(math.degrees(math.sin(a)) * 0.35, 0, -math.degrees(math.cos(a)) * 0.35))
        b.mat(f"{n}/Crown{i}", color=[1.0, 0.5, 0.1], emissive=[1.0, 0.4, 0.05], emissive_strength=6.0)
    b.spawn("sphere", "Core", (0, 0.4, -1.0), parent=n, scale=0.7)
    b.mat(f"{n}/Core", color=[1.0, 0.3, 0.05], emissive=[1.0, 0.3, 0.02], emissive_strength=10.0, unlit=True)
    for i, sx in enumerate((-1, 1)):
        b.spawn("cube", f"Arm{i}", (sx * 1.45, 0.3, 0), parent=n, scale=(0.6, 2.4, 0.7), rot=(10, 0, sx * 12))
        b.mat(f"{n}/Arm{i}", color=[0.16, 0.09, 0.07], roughness=0.6)
        b.spawn("sphere", f"Fist{i}", (sx * 1.6, -0.9, -0.2), parent=n, scale=0.9)
        b.mat(f"{n}/Fist{i}", color=[0.3, 0.1, 0.05], emissive=[1.0, 0.25, 0.02], emissive_strength=2.0)
    b.spawn("point_light", "CoreLight", (0, 0.5, -1.4), parent=n, color=[1.0, 0.4, 0.1])
    b.comp(f"{n}/CoreLight", "PointLight", {"intensity": 200000.0, "range": 8.0})
    b.run(n)
    finish(n)

# ------------------------------------------------------------------ heroes


def hero_root(b, n, cls, hurt_col=(1.0, 0.2, 0.15)):
    b.spawn("empty", n, (0, 0, 0))
    b.comp(n, "CharacterController3d", {"keyboard": False, "speed": 5.0, "radius": 0.4, "height": 1.8, "face_movement": True})
    b.comp(n, "Script", script("scripts/player.rhai", **{"class": cls}))
    b.comp(n, "Spawner", SPAWNER_OFF)
    b.comp(n, "ParticleEmitter", emitter(rate=220.0, shape={"Sphere": {"radius": 0.4}}, start_color=srgba(*hurt_col),
                                         end_color=srgba(0.4, 0.0, 0.0, 0.0)))
    # shared FX children
    b.spawn("sphere", "WardBubble", (0, 0.9, 0), parent=n, scale=2.8)
    b.comp(f"{n}/WardBubble", "ShaderMaterial", {"shader": "shaders/ward_bubble.wgsl", "color": rgba(0.3, 0.7, 1.0, 0.9),
                                                 "secondary_color": rgba(0.6, 0.9, 1.0), "transparent": True,
                                                 "double_sided": True, "cast_shadows": False, "unlit": True})
    b.comp(f"{n}/WardBubble", "Visibility", "Hidden")
    b.spawn("empty", "SwingFX", (0, 1.0, -1.1), parent=n, rot=(-90, 0, 0))
    b.comp(f"{n}/SwingFX", "ParticleEmitter", emitter(rate=0.0, spread_degrees=70.0, speed=7.0, gravity=[0, -2, 0], drag=3.0,
                                                      start_color=srgba(1.0, 0.9, 0.5), end_color=srgba(1.0, 0.5, 0.1, 0.0),
                                                      lifetime=0.3))
    b.spawn("empty", "NovaFX", (0, 0.4, 0), parent=n)
    b.comp(f"{n}/NovaFX", "ParticleEmitter", emitter(rate=0.0, spread_degrees=180.0, speed=10.0, gravity=[0, 0, 0], drag=2.5,
                                                     lifetime=0.6, start_size=0.25, start_color=srgba(0.6, 0.9, 1.0),
                                                     end_color=srgba(0.2, 0.4, 1.0, 0.0), max_particles=600))
    b.spawn("empty", "HealFX", (0, 0.1, 0), parent=n)
    b.comp(f"{n}/HealFX", "ParticleEmitter", emitter(rate=0.0, shape={"Disc": {"radius": 0.8}}, spread_degrees=15.0, speed=2.5,
                                                     gravity=[0, 1.0, 0], lifetime=1.0, start_size=0.15,
                                                     start_color=srgba(0.4, 1.0, 0.4), end_color=srgba(0.9, 1.0, 0.5, 0.0)))
    b.spawn("point_light", "HeroLight", (0, 2.5, 0), parent=n)
    b.comp(f"{n}/HeroLight", "PointLight", {"intensity": 60000.0, "range": 7.0, "color": rgba(1.0, 0.85, 0.7)})


def hero_prefab(cls):
    import os, shutil
    r = one("create_prefab", {"entity": "Player"})
    print("  prefab", r and r["path"])
    one("delete", {"entity": r["instance"]["id"]})
    pre = os.path.join(os.path.dirname(__file__), "..", "assets", r["path"])
    dst = os.path.join(os.path.dirname(__file__), "..", "assets", "prefabs", f"Hero_{cls}.scn.ron")
    shutil.move(pre, dst)
    print("  moved to", dst)


if want("Hero_Warden"):
    n = "Player"
    b = B()
    hero_root(b, n, "warden")
    b.spawn("capsule", "Body", (0, 0.9, 0), parent=n, color=[0.35, 0.45, 0.6])
    b.comp(f"{n}/Body", "MeshPrimitive", {"Capsule": {"radius": 0.38, "length": 0.9}})
    b.mat(f"{n}/Body", metallic=0.7, roughness=0.35)
    b.spawn("sphere", "Head", (0, 1.65, 0), parent=n, scale=0.5, color=[0.55, 0.6, 0.7])
    b.mat(f"{n}/Head", metallic=0.8, roughness=0.3)
    b.spawn("cube", "Visor", (0, 1.65, -0.22), parent=n, scale=(0.35, 0.06, 0.08))
    b.mat(f"{n}/Visor", color=[0.3, 0.8, 1.0], emissive=[0.3, 0.8, 1.0], emissive_strength=6.0)
    b.spawn("cube", "Shield", (-0.5, 1.0, -0.15), parent=n, scale=(0.1, 0.95, 0.75), color=[0.2, 0.3, 0.5])
    b.mat(f"{n}/Shield", metallic=0.6, roughness=0.4)
    b.spawn("cylinder", "Haft", (0.5, 1.0, -0.25), parent=n, rot=(35, 0, 0), scale=(0.1, 1.3, 0.1), color=[0.35, 0.22, 0.12])
    b.spawn("cube", "HammerHead", (0.5, 1.55, -0.62), parent=n, rot=(35, 0, 0), scale=(0.45, 0.28, 0.3), color=[0.5, 0.5, 0.55])
    b.mat(f"{n}/HammerHead", metallic=0.9, roughness=0.3)
    b.run("Warden")
    hero_prefab("Warden")

if want("Hero_Hexblade"):
    n = "Player"
    b = B()
    hero_root(b, n, "hexblade")
    b.spawn("cone", "Robe", (0, 0.75, 0), parent=n, color=[0.32, 0.12, 0.4])
    b.comp(f"{n}/Robe", "MeshPrimitive", {"Cone": {"radius": 0.48, "height": 1.5}})
    b.spawn("sphere", "Head", (0, 1.6, 0), parent=n, scale=0.46, color=[0.85, 0.7, 0.6])
    b.spawn("cone", "Hood", (0, 1.78, 0.03), parent=n, scale=(0.55, 0.6, 0.55), color=[0.25, 0.08, 0.32])
    b.spawn("sphere", "Orb", (0.5, 1.35, -0.35), parent=n, scale=0.28)
    b.mat(f"{n}/Orb", color=[1.0, 0.45, 0.1], emissive=[1.0, 0.4, 0.05], emissive_strength=12.0, unlit=True)
    b.comp(f"{n}/Orb", "Oscillator", {"amplitude": 0.12, "frequency_hz": 1.2})
    b.spawn("cube", "Blade", (-0.45, 1.0, -0.2), parent=n, rot=(20, 0, 0), scale=(0.05, 1.1, 0.12), color=[0.7, 0.6, 1.0])
    b.mat(f"{n}/Blade", emissive=[0.5, 0.2, 1.0], emissive_strength=3.0, metallic=0.8)
    b.run("Hexblade")
    hero_prefab("Hexblade")

if want("Hero_Thornseer"):
    n = "Player"
    b = B()
    hero_root(b, n, "thornseer")
    b.spawn("capsule", "Body", (0, 0.88, 0), parent=n, color=[0.25, 0.45, 0.2])
    b.comp(f"{n}/Body", "MeshPrimitive", {"Capsule": {"radius": 0.33, "length": 0.9}})
    b.spawn("sphere", "Head", (0, 1.6, 0), parent=n, scale=0.44, color=[0.75, 0.6, 0.45])
    b.spawn("cone", "LeafCap", (0, 1.82, 0), parent=n, scale=(0.5, 0.35, 0.5), color=[0.3, 0.6, 0.2])
    b.spawn("torus", "Bow", (0.45, 1.1, -0.15), parent=n, rot=(0, 0, 90), scale=(1.0, 0.25, 1.0), color=[0.45, 0.28, 0.12])
    b.comp(f"{n}/Bow", "MeshPrimitive", {"Torus": {"minor_radius": 0.04, "major_radius": 0.6}})
    b.spawn("cylinder", "Quiver", (0, 1.1, 0.35), parent=n, rot=(-15, 0, 0), scale=(0.25, 0.8, 0.25), color=[0.35, 0.2, 0.1])
    for i in range(3):
        b.spawn("sphere", f"Bud{i}", (-0.1 + i * 0.1, 1.55, 0.4), parent=n, scale=0.1)
        b.mat(f"{n}/Bud{i}", color=[0.6, 1.0, 0.3], emissive=[0.5, 1.0, 0.3], emissive_strength=5.0)
    b.run("Thornseer")
    hero_prefab("Thornseer")

print(one("list_assets", {"path": "prefabs"}))
