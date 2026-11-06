"""Builds the island scene through the editor API (step 1: world). Run against a fresh main scene."""
import sys, json
sys.path.insert(0, __file__.rsplit("\\", 1)[0].rsplit("/", 1)[0])
from rpc import call, batch


def srgba(h, a=1.0):
    h = h.lstrip("#")
    return {"Srgba": {"red": int(h[0:2], 16) / 255, "green": int(h[2:4], 16) / 255, "blue": int(h[4:6], 16) / 255, "alpha": a}}


def show(res):
    for i, r in enumerate(res):
        if "ok" not in r:
            print(i, r)


SKY = "#9ccbea"

cmds = [
    ("set_component", {"entity": "Environment", "component": "Environment",
                       "value": {"clear_color": SKY, "ambient_brightness": 450.0, "ambient_color": [1.0, 0.97, 0.92]}}),
    ("set_component", {"entity": "Sun", "component": "DirectionalLight",
                       "value": {"illuminance": 9000.0, "shadow_maps_enabled": True, "color": [1.0, 0.95, 0.85]}}),
    ("set_transform", {"entity": "Sun", "position": [0, 30, 0], "rotation": [-55, 35, 0]}),
    ("set_component", {"entity": "Main Camera", "component": "GameCamera", "value": {"fov_degrees": 60.0, "far": 600.0}}),
    ("add_component", {"entity": "Main Camera", "component": "CameraEffects",
                       "value": {"bloom_intensity": 0.18, "fog": "Linear", "fog_color": SKY, "fog_start": 35.0, "fog_end": 160.0,
                                 "fog_sun_color": [1.0, 0.9, 0.7, 0.35], "tonemapping": "AgX"}}),
    ("set_transform", {"entity": "Main Camera", "position": [0, 5, 9], "rotation": [-20, 0, 0]}),
    # Island: grass disc on a wider sand disc.
    ("delete", {"entity": "Ground"}),
    ("spawn", {"kind": "cylinder", "name": "Island", "position": [0, -2, 0], "color": "#6a9a45"}),
    ("set_component", {"entity": "Island", "component": "MeshPrimitive", "value": {"Cylinder": {"radius": 44.0, "height": 4.0}}}),
    ("set_material", {"entity": "Island", "roughness": 0.95}),
    ("add_component", {"entity": "Island", "component": "Collider3d"}),
    ("spawn", {"kind": "cylinder", "name": "Beach", "position": [0, -2.2, 0], "color": "#dcc890"}),
    ("set_component", {"entity": "Beach", "component": "MeshPrimitive", "value": {"Cylinder": {"radius": 50.0, "height": 4.0}}}),
    ("set_material", {"entity": "Beach", "roughness": 1.0}),
    ("add_component", {"entity": "Beach", "component": "Collider3d"}),
    # A grassy hill (flattened sphere) for some relief.
    ("spawn", {"kind": "sphere", "name": "Hill", "position": [-22, -3.2, -18], "scale": [18, 8, 14], "color": "#5f8f3e"}),
    ("set_material", {"entity": "Hill", "roughness": 0.95}),
    ("add_component", {"entity": "Hill", "component": "Collider3d", "value": {"shape": "TrimeshFromMesh"}}),
    # Sea.
    ("spawn", {"kind": "plane", "name": "Sea", "position": [0, -0.45, 0]}),
    ("set_component", {"entity": "Sea", "component": "MeshPrimitive", "value": {"Plane": {"size": [420.0, 420.0]}}}),
    ("add_component", {"entity": "Sea", "component": "ShaderMaterial",
                       "value": {"shader": "shaders/sea.wgsl", "color": [0.04, 0.22, 0.42, 0.95], "secondary_color": [0.25, 0.75, 0.75, 1.0],
                                 "params": [1.0, 1.0, 1.0, 1.0], "extra_params": [50.0, 16.0, 0.0, 0.0],
                                 "roughness": 0.12, "transparent": True, "cast_shadows": False}}),
]
show(batch(cmds))
print(call("info")[0]["scene_entities"])
