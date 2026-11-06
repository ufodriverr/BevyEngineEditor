"""Player, orb pool, effects, HUD and the world manager, through the editor API."""
import sys
sys.path.insert(0, __file__.replace("\\", "/").rsplit("/", 1)[0])
from rpc import call, batch


def run(cmds, tag):
    res = batch(cmds)
    for i, x in enumerate(res):
        if "ok" not in x:
            print(tag, i, x)
    return res


def lin(r, g, b, a=1.0):
    return {"LinearRgba": {"red": r, "green": g, "blue": b, "alpha": a}}


# ---- player: controller root + primitive body ------------------------------------------------
run([
    ("spawn", {"kind": "empty", "name": "Player", "position": [0, 0.1, 12], "select": False}),
    ("add_component", {"entity": "Player", "component": "CharacterController3d",
                       "value": {"radius": 0.35, "height": 1.7, "speed": 5.0, "jump_speed": 7.0, "gravity": 20.0,
                                 "keyboard": False, "face_movement": True}}),
    ("add_component", {"entity": "Player", "component": "Script", "value": {"path": "scripts/player.rhai"}}),
    ("spawn", {"kind": "capsule", "name": "PlayerBody", "parent": "Player", "position": [0, 0.8, 0], "scale": [0.62, 0.62, 0.55],
               "color": "#3f6fb5", "select": False}),
    ("spawn", {"kind": "sphere", "name": "PlayerHead", "parent": "Player", "position": [0, 1.5, 0], "scale": 0.42,
               "color": "#f0c9a0", "select": False}),
    ("spawn", {"kind": "cube", "name": "PlayerHair", "parent": "Player", "position": [0, 1.66, 0.04], "scale": [0.44, 0.14, 0.42],
               "color": "#5a3a22", "select": False}),
    ("spawn", {"kind": "cube", "name": "PlayerPack", "parent": "Player", "position": [0, 0.95, 0.28], "scale": [0.4, 0.5, 0.2],
               "color": "#8a5a2b", "select": False}),
    ("spawn", {"kind": "sphere", "name": "PlayerEyeL", "parent": "Player", "position": [-0.08, 1.53, -0.19], "scale": 0.06,
               "color": "#1e1a16", "select": False}),
    ("spawn", {"kind": "sphere", "name": "PlayerEyeR", "parent": "Player", "position": [0.08, 1.53, -0.19], "scale": 0.06,
               "color": "#1e1a16", "select": False}),
    # The club pivots at the hand: an empty "PlayerClub" with the stick as its child.
    ("spawn", {"kind": "empty", "name": "PlayerClub", "parent": "Player", "position": [0.38, 0.95, -0.1], "rotation": [-15, 0, 0],
               "select": False}),
    ("spawn", {"kind": "cylinder", "name": "ClubStick", "parent": "Player/PlayerClub", "position": [0, 0.35, 0], "scale": [0.09, 0.75, 0.09],
               "color": "#7a5230", "select": False}),
    ("spawn", {"kind": "sphere", "name": "ClubHead", "parent": "Player/PlayerClub", "position": [0, 0.72, 0], "scale": [0.2, 0.26, 0.2],
               "color": "#6b4426", "select": False}),
], "player")

# ---- orb pool: one dynamic orb resting on a hidden shelf under the island ---------------------
run([
    ("spawn", {"kind": "cube", "name": "OrbShelf", "position": [0, -60.5, 0], "scale": [3, 1, 3], "select": False}),
    ("add_component", {"entity": "OrbShelf", "component": "Collider3d"}),
    ("set_component", {"entity": "OrbShelf", "component": "Visibility", "value": "Hidden"}),
    ("spawn", {"kind": "sphere", "name": "Orb", "position": [0, -59.8, 0], "scale": 0.3, "color": "#f2f2f2", "select": False}),
    ("set_material", {"entity": "Orb", "roughness": 0.25, "metallic": 0.1}),
    ("spawn", {"kind": "torus", "name": "OrbBand", "parent": "Orb", "position": [0, 0, 0], "scale": [0.85, 2.0, 0.85], "color": "#e0392b", "select": False}),
    ("spawn", {"kind": "sphere", "name": "OrbGem", "parent": "Orb", "position": [0, 0, -0.5], "scale": 0.25, "color": "#7fe0ff", "select": False}),
    ("set_material", {"entity": "Orb/OrbGem", "emissive": "#7fe0ff", "emissive_strength": 4.0}),
    ("add_component", {"entity": "Orb", "component": "RigidBody3d",
                       "value": {"kind": "Dynamic", "mass": 0.3, "ccd": True, "can_sleep": False, "linear_damping": 0.05}}),
    ("add_component", {"entity": "Orb", "component": "Collider3d", "value": {"restitution": 0.35, "friction": 0.6}}),
    ("add_component", {"entity": "Orb", "component": "Script", "value": {"path": "scripts/orb.rhai"}}),
], "orb")

# ---- particle effects (moved to the hit point, then burst) -----------------------------------
def emitter(name, start, end, size, speed, gravity, blend, lifetime=0.7, spread=70.0, intensity=1.0):
    return [
        ("spawn", {"kind": "empty", "name": name, "position": [0, -30, 0], "select": False}),
        ("add_component", {"entity": name, "component": "ParticleEmitter",
                           "value": {"emitting": False, "rate": 0.0, "max_particles": 300, "lifetime": lifetime, "lifetime_random": 0.3,
                                     "speed": speed, "speed_random": 0.5, "spread_degrees": spread, "gravity": gravity,
                                     "drag": 0.5, "start_size": size, "end_size": size * 0.2, "start_color": start, "end_color": end,
                                     "intensity": intensity, "shape": {"Sphere": {"radius": 0.2}}, "blend": blend}}),
    ]

run(
    emitter("HitFX", lin(1.0, 0.85, 0.4), lin(1.0, 0.2, 0.05, 0.0), 0.16, 5.0, [0, -6, 0], "Additive", 0.45, 80, 3.0)
    + emitter("WoodFX", lin(0.45, 0.28, 0.12), lin(0.35, 0.22, 0.1, 0.0), 0.14, 3.5, [0, -9, 0], "Alpha", 0.8)
    + emitter("StoneFX", lin(0.55, 0.55, 0.52), lin(0.4, 0.4, 0.4, 0.0), 0.13, 3.5, [0, -9, 0], "Alpha", 0.8)
    + emitter("ShardFX", lin(0.4, 0.85, 1.0), lin(0.2, 0.4, 1.0, 0.0), 0.12, 4.0, [0, -4, 0], "Additive", 0.7, 90, 4.0)
    + emitter("CaptureFX", lin(0.5, 0.95, 1.0), lin(1.0, 1.0, 1.0, 0.0), 0.2, 3.0, [0, 1.5, 0], "Additive", 1.0, 180, 5.0),
    "fx")

# ---- HUD ------------------------------------------------------------------------------------
def hud(name, anchor, offset, size, text, color=(1, 1, 1)):
    return [
        ("spawn", {"kind": "empty", "name": name, "select": False}),
        ("add_component", {"entity": name, "component": "HudText",
                           "value": {"text": text, "anchor": anchor, "offset": offset, "font_size": size,
                                     "color": lin(*color), "shadow": True}}),
    ]

run(
    hud("HudStatus", "TopLeft", [16, 14], 18, "HP")
    + hud("HudClock", "TopCenter", [0, 10], 18, "Day 1 8:00")
    + hud("HudTarget", "TopCenter", [0, 40], 20, "", (1.0, 0.95, 0.75))
    + hud("HudParty", "TopRight", [16, 14], 17, "Party")
    + hud("HudItems", "BottomLeft", [16, 16], 18, "Items")
    + hud("HudMsg", "BottomCenter", [0, 70], 17, "", (0.95, 0.95, 1.0))
    + hud("HudDmg", "Center", [60, -60], 34, "", (1.0, 0.9, 0.4))
    + hud("HudHelp", "BottomRight", [16, 16], 14,
          "WASD move  Shift sprint  Space jump\nLMB/F attack  Q aim+throw orb  C craft orb\nArrows camera  N skip 3 h", (0.85, 0.85, 0.85)),
    "hud")

# ---- world manager (day/night, clock) ------------------------------------------------------
run([
    ("spawn", {"kind": "empty", "name": "World", "select": False}),
    ("add_component", {"entity": "World", "component": "Script", "value": {"path": "scripts/world.rhai"}}),
], "world")
print(call("info")[0]["scene_entities"])
