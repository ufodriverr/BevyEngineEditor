"""Builds the creature prefabs from the kit's creatures.ron body data (primitives in units of the body radius,
facing -Z, `mirror` adds an x-mirrored copy), through the editor API, then turns each into a prefab."""
import sys
sys.path.insert(0, __file__.replace("\\", "/").rsplit("/", 1)[0])
from rpc import call, batch

# (shape, size, at, color, rot, glow, mirror) copied from capture-kit-bevy/content/creatures.ron
SPECIES = {
    "fluffin": dict(
        name="Fluffin", element="Neutral", hp=75, melee=65, defense=70, size=0.42, walk=1.3, run=4.6, sight=15,
        sight_angle=140, catch_rate=1.2, exp_rate=0.9, temper="timid", levels=(1, 3), drop="fluff",
        body=("ball", (1.0, 0.96, 1.0), (0.0, 0.98, 0.0), "F3EBDD"),
        parts=[
            ("ball", (0.17, 0.62, 0.12), (0.3, 1.95, -0.2), "F3EBDD", (0, 0, -12), 0, True),
            ("ball", (0.1, 0.44, 0.06), (0.3, 1.95, -0.31), "F2B8C0", (0, 0, -12), 0, True),
            ("ball", (0.07, 0.09, 0.05), (0.24, 1.14, -0.93), "1E1A16", (0, 0, 0), 0, True),
            ("ball", (0.08, 0.06, 0.05), (0.0, 1.0, -0.99), "E58A98", (0, 0, 0), 0, False),
            ("ball", (0.28, 0.26, 0.28), (0.0, 0.9, 0.96), "FFFFFF", (0, 0, 0), 0, False),
            ("ball", (0.2, 0.14, 0.3), (0.4, 0.1, -0.3), "E8DCC8", (0, 0, 0), 0, True),
        ]),
    "mossnut": dict(
        name="Mossnut", element="Earth", hp=85, melee=70, defense=95, size=0.45, walk=0.9, run=2.6, sight=14,
        sight_angle=110, catch_rate=1.0, exp_rate=1.0, temper="neutral", levels=(2, 4), drop="stone",
        body=("ball", (1.0, 0.72, 1.12), (0.0, 0.78, 0.0), "6E8A3C"),
        parts=[
            ("ball", (0.86, 0.3, 0.96), (0.0, 1.22, 0.05), "4F7A2A", (0, 0, 0), 0, False),
            ("ball", (0.28, 0.2, 0.28), (0.32, 1.38, 0.2), "7FB04A", (0, 0, 0), 0, True),
            ("ball", (0.42, 0.4, 0.44), (0.0, 0.72, -1.1), "B8A46E", (0, 0, 0), 0, False),
            ("ball", (0.07, 0.09, 0.05), (0.17, 0.84, -1.48), "1E1A16", (0, 0, 0), 0, True),
            ("cyl", (0.26, 0.4, 0.26), (0.55, 0.22, -0.5), "A89660", (0, 0, 0), 0, True),
            ("cyl", (0.26, 0.4, 0.26), (0.55, 0.22, 0.55), "A89660", (0, 0, 0), 0, True),
        ]),
    "kindlet": dict(
        name="Kindlet", element="Fire", hp=70, melee=75, defense=65, size=0.38, walk=1.4, run=4.2, sight=16,
        sight_angle=130, catch_rate=1.0, exp_rate=1.1, temper="aggressive", levels=(3, 6), drop="ember_sac",
        body=("ball", (0.72, 0.62, 1.18), (0.0, 0.66, 0.0), "E0612B"),
        parts=[
            ("ball", (0.52, 0.48, 0.56), (0.0, 0.86, -1.05), "EE7A3A", (0, 0, 0), 0, False),
            ("ball", (0.08, 0.1, 0.05), (0.2, 1.0, -1.52), "1E1A16", (0, 0, 0), 0, True),
            ("ball", (0.3, 0.12, 0.34), (0.0, 1.22, -0.2), "F2C14E", (0, 0, 0), 0, False),
            ("cone", (0.34, 1.0, 0.34), (0.0, 0.62, 1.3), "D0542A", (-80, 0, 0), 0, False),
            ("ball", (0.3, 0.38, 0.3), (0.0, 0.78, 2.0), "FFB02E", (0, 0, 0), 6.0, False),
            ("cyl", (0.2, 0.36, 0.2), (0.5, 0.2, -0.45), "C24E24", (0, 0, 0), 0, True),
            ("cyl", (0.2, 0.36, 0.2), (0.5, 0.2, 0.5), "C24E24", (0, 0, 0), 0, True),
        ]),
}

# Unit primitives as in ck_game creatures.rs: radius / half extent 1.
MESH = {
    "ball": ("sphere", {"Sphere": {"radius": 1.0}}),
    "cyl": ("cylinder", {"Cylinder": {"radius": 1.0, "height": 2.0}}),
    "cone": ("cone", {"Cone": {"radius": 1.0, "height": 2.0}}),
}


def part_cmds(root, pname, shape, size, at, color, rot, glow, r, flip):
    s = -1.0 if flip else 1.0
    kind, prim = MESH[shape]
    path = f"{root}/{pname}"
    cmds = [
        ("spawn", {"kind": kind, "name": pname, "parent": root, "select": False,
                   "position": [at[0] * r * s, at[1] * r, at[2] * r],
                   "rotation": [rot[0], rot[1] * s, rot[2] * s],
                   "scale": [size[0] * r, size[1] * r, size[2] * r], "color": "#" + color}),
    ]
    return cmds, path, prim, glow


def build(sid, at):
    sp = SPECIES[sid]
    r = sp["size"]
    root = f"Wild {sp['name']}"
    params = [
        ("species", {"Text": sid}), ("species_name", {"Text": sp["name"]}), ("element", {"Text": sp["element"]}),
        ("hp", {"Number": float(sp["hp"])}), ("melee", {"Number": float(sp["melee"])}),
        ("defense", {"Number": float(sp["defense"])}), ("catch_rate", {"Number": sp["catch_rate"]}),
        ("exp_rate", {"Number": sp["exp_rate"]}), ("walk_speed", {"Number": sp["walk"]}),
        ("run_speed", {"Number": sp["run"]}), ("sight", {"Number": float(sp["sight"])}),
        ("sight_angle", {"Number": float(sp["sight_angle"])}), ("temper", {"Text": sp["temper"]}),
        ("min_level", {"Number": float(sp["levels"][0])}), ("max_level", {"Number": float(sp["levels"][1])}),
        ("body_name", {"Text": sp["name"] + "Body"}), ("cry", {"Text": f"sfx/cry_{sid}.ogg"}),
        ("drop_item", {"Text": sp["drop"]}),
    ]
    cmds = [
        ("spawn", {"kind": "empty", "name": root, "position": at, "select": False}),
        ("add_component", {"entity": root, "component": "CharacterController3d",
                           "value": {"radius": round(r * 0.95, 3), "height": round(r * 2.3, 3), "speed": sp["walk"],
                                     "jump_speed": 4.0, "keyboard": False, "face_movement": True}}),
        ("add_component", {"entity": root, "component": "Script",
                           "value": {"path": "scripts/creature.rhai",
                                     "params": [{"name": n, "value": v} for n, v in params]}}),
    ]
    entries = [("body", sp["body"] + ((0, 0, 0), 0, False))] + [("part", p) for p in sp["parts"]]
    mats = []
    for kind, (shape, size, pat, color, rot, glow, mirror) in entries:
        pname = sp["name"] + "Body" if kind == "body" else "Part"
        for flip in ([False, True] if mirror else [False]):
            c, path, prim, g = part_cmds(root, pname, shape, size, pat, color, rot, glow, r, flip)
            cmds += c
            mats.append((len(cmds) - 1, prim, g, color))
    res = batch(cmds)
    for i, x in enumerate(res):
        if "ok" not in x:
            print(sid, i, x)
    # Set unit meshes / glow on the spawned parts by id.
    fix = []
    for idx, prim, g, color in mats:
        eid = res[idx]["ok"]["id"]
        fix.append(("set_component", {"entity": eid, "component": "MeshPrimitive", "value": prim}))
        fix.append(("set_material", {"entity": eid, "roughness": 0.85}))
        if g:
            fix.append(("set_material", {"entity": eid, "emissive": "#" + color, "emissive_strength": g}))
    for i, x in enumerate(batch(fix)):
        if "ok" not in x:
            print(sid, "fix", i, x)
    return root


if __name__ == "__main__":
    x = -6.0
    for sid in SPECIES:
        root = build(sid, [x, 0.0, 6.0])
        x += 3.0
        print(root, call("create_prefab", {"entity": root})[0])
