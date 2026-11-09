"""Writes games/arena_test/assets/scenes/arena.scn.ron: the Arena Test level, its two fighters,
the camera, the HUD and the game rules, in the editor's scene format.

Why a script: the level was made without a running editor (the agents that built it may not run
cargo), so the scene file is written directly, with every field of every component spelled out
the way the editor saves it. Open the result in the editor and keep editing it there. See
GAPS.md for what the editor.* API would have needed to build this live.

Run: python games/arena_test/_dev/build_level.py
"""

import math
import os

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "assets", "scenes", "arena.scn.ron")


def f(x):
    """A float the way the editor writes it (always with a decimal point)."""
    x = float(x)
    if x == int(x) and abs(x) < 1e15:
        return f"{int(x)}.0"
    return repr(round(x, 7))


def vec(*v):
    return "(" + ", ".join(f(x) for x in v) + ")"


def srgba(r, g, b, a=1.0, ind=10):
    p = " " * ind
    return f"Srgba((\n{p}  red: {f(r)},\n{p}  green: {f(g)},\n{p}  blue: {f(b)},\n{p}  alpha: {f(a)},\n{p}))"


def linear(r, g, b, a=1.0, ind=10):
    p = " " * ind
    return f"LinearRgba((\n{p}  red: {f(r)},\n{p}  green: {f(g)},\n{p}  blue: {f(b)},\n{p}  alpha: {f(a)},\n{p}))"


def quat_y(deg):
    a = math.radians(deg) / 2
    return (0.0, math.sin(a), 0.0, math.cos(a))


def quat_x(rad):
    a = rad / 2
    return (math.sin(a), 0.0, 0.0, math.cos(a))


def yaw_facing(frm, to):
    """Degrees about +Y that face from `frm` toward `to` (0 looks along -Z)."""
    dx, dz = to[0] - frm[0], to[2] - frm[2]
    return math.degrees(math.atan2(-dx, -dz))


class Scene:
    def __init__(self):
        self.next_id = 4294967000
        self.entities = []  # (id, [(type_path, ron_value)])

    def add(self, name, pos=(0, 0, 0), rot=(0.0, 0.0, 0.0, 1.0), scale=(1, 1, 1), parent=None, comps=()):
        eid = self.next_id
        self.next_id -= 1
        c = [
            ("bevy_camera::visibility::Visibility", "Inherited"),
            ("bevy_ecs::name::Name", f'"{name}"'),
            (
                "bevy_transform::components::transform::Transform",
                "(\n          translation: " + vec(*pos) + ",\n          rotation: " + vec(*rot) + ",\n          scale: " + vec(*scale) + ",\n        )",
            ),
        ]
        if parent is not None:
            c.append(("bevy_ecs::hierarchy::ChildOf", f"({parent})"))
        c.extend(comps)
        self.entities.append((eid, c))
        return eid

    def write(self, path):
        out = ["(", "  resources: {},", "  entities: {"]
        for eid, comps in self.entities:
            out.append(f"    {eid}: (")
            out.append("      components: {")
            for tp, val in sorted(comps, key=lambda x: x[0]):
                out.append(f'        "{tp}": {val},')
            out.append("      },")
            out.append("    ),")
        out.append("  },")
        out.append(")")
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", newline="\n") as fh:
            fh.write("\n".join(out) + "\n")


def material(r, g, b, rough=0.7, emissive=(0, 0, 0), unlit=False):
    return (
        "editor_runtime::components::MaterialSpec",
        "(\n          base_color: " + srgba(r, g, b) + ",\n          metallic: 0.0,\n          roughness: " + f(rough)
        + ",\n          emissive: " + linear(*emissive) + ",\n          emissive_strength: 1.0,\n          texture: \"\",\n          unlit: "
        + ("true" if unlit else "false") + ",\n          double_sided: false,\n          transparent: false,\n        )",
    )


def cube(x, y, z):
    return ("editor_runtime::components::MeshPrimitive", f"Cube(\n          size: {vec(x, y, z)},\n        )")


def collider():
    return (
        "editor_physics::Collider3d",
        "(\n          shape: Auto,\n          offset: (0.0, 0.0, 0.0),\n          sensor: false,\n          friction: 0.6,\n          restitution: 0.0,\n          layer: \"Default\",\n          material: \"\",\n        )",
    )


def block(s, name, pos, size, color, rot=(0.0, 0.0, 0.0, 1.0), parent=None):
    return s.add(name, pos, rot, parent=parent, comps=[cube(*size), material(*color), collider()])


def tag(t):
    return ("editor_runtime::components::Tag", f'("{t}")')


def hud_slot(kind):
    return ("arena_test::rules::HudSlot", f"(\n          kind: {kind},\n        )")


def hud_bar(value, size, fill, anchor, offset, follow="", world=None):
    return (
        "editor_gameplay::hud::HudBar",
        "(\n          value: " + f(value) + ",\n          size: " + vec(*size) + ",\n          fill: " + linear(*fill) + ",\n          background: "
        + linear(0, 0, 0, 0.6) + ",\n          anchor: " + anchor + ",\n          offset: " + vec(*offset) + ",\n          camera: \"\",\n          follow: \""
        + follow + "\","
        + ("" if world is None else "\n          world_offset: " + vec(*world) + ",")
        + "\n        )",
    )


def hit_marker():
    return (
        "editor_gameplay::hud::HudHitMarker",
        "(\n          size: 9.0,\n          thickness: 2.0,\n          gap: 6.0,\n          color: " + linear(1, 1, 1, 0.95)
        + ",\n          duration: 0.25,\n          anchor: Center,\n          offset: (0.0, 0.0),\n          camera: \"\",\n          follow: \"\","
        + "\n          world_offset: (0.0, 0.0, 0.0),\n        )",
    )


def hud_text(text, size, color, anchor, offset):
    return (
        "editor_gameplay::hud::HudText",
        "(\n          text: \"" + text.replace("\n", "\\n") + "\",\n          font_size: " + f(size) + ",\n          color: " + linear(*color)
        + ",\n          anchor: " + anchor + ",\n          offset: " + vec(*offset) + ",\n          shadow: true,\n          camera: \"\",\n          follow: \"\",\n        )",
    )


def hud_image(size, color, anchor):
    return (
        "editor_gameplay::hud::HudImage",
        "(\n          image: \"\",\n          size: " + vec(*size) + ",\n          color: " + linear(*color) + ",\n          anchor: " + anchor
        + ",\n          offset: (0.0, 0.0),\n          camera: \"\",\n          follow: \"\",\n        )",
    )


def controller():
    # speed = the walk speed (the game moves the fighters by `CharacterState::motion`, a velocity,
    # so the controller's speed is only for its built-in input); gravity is the fighters' gravity
    return (
        "editor_physics::character::CharacterController3d",
        "(\n          radius: 0.4,\n          height: 1.8,\n          speed: 6.5,\n          jump_speed: 8.5,\n          gravity: 22.0,\n          max_slope_degrees: 50.0,\n          step_offset: 0.3,\n          skin_width: 0.01,\n          push_deceleration: 20.0,\n          keyboard: false,\n          face_movement: false,\n          turning: Instant,\n          relative_to: \"\",\n          layer: \"Default\",\n        )",
    )


def fighter(team):
    return (
        "arena_test::rules::Fighter",
        f"(\n          team: {team},\n          kit: [\n            \"Rifle\",\n            \"Scatter\",\n            \"Rail\",\n            \"Blade\",\n          ],\n        )",
    )


def rules():
    # The movement tempo and the weapon table live in the ArenaTuning data asset
    # (assets/data/arena_tuning.asset.ron, edited in the editor's Inspector); the rules point at it.
    return (
        "arena_test::rules::ArenaRules",
        "(\n          tuning: (\n            path: \"data/arena_tuning.asset.ron\",\n          ),\n"
        "          respawn_delay: 3.0,\n          spawn_protect: 2.0,\n          kill_height: -20.0,\n        )",
    )


def ramp(s, name, low, high, width, color, parent=None):
    """A ramp from the ground point `low` (x, y, z) up to `high`, as a turned box 0.4 thick."""
    (x0, y0, z0), (x1, y1, z1) = low, high
    run = math.hypot(x1 - x0, z1 - z0)
    rise = y1 - y0
    length = math.hypot(run, rise)
    theta = math.atan2(rise, run)
    # the box's local +Z runs down the slope toward `low`: built along z, rising toward -z
    # (rotation about X by +theta), then turned about Y to point the high end at `high`
    heading = math.atan2(-(x1 - x0), -(z1 - z0))
    qy = quat_y(math.degrees(heading))
    qx = quat_x(theta)
    # q = qy * qx
    w1, x1q, y1q, z1q = qy[3], qy[0], qy[1], qy[2]
    w2, x2q, y2q, z2q = qx[3], qx[0], qx[1], qx[2]
    q = (
        w1 * x2q + x1q * w2 + y1q * z2q - z1q * y2q,
        w1 * y2q - x1q * z2q + y1q * w2 + z1q * x2q,
        w1 * z2q + x1q * y2q - y1q * x2q + z1q * w2,
        w1 * w2 - x1q * x2q - y1q * y2q - z1q * z2q,
    )
    mid = ((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2)
    # push the box down by half its thickness along the slope's normal
    # the top face's normal: rot_y(heading) * rot_x(theta) * +Y (it leans toward the low end)
    nx, ny, nz = math.sin(heading) * math.sin(theta), math.cos(theta), math.cos(heading) * math.sin(theta)
    t = 0.2
    pos = (mid[0] - nx * t, mid[1] - ny * t, mid[2] - nz * t)
    return block(s, name, pos, (width, 0.4, length), color, rot=q, parent=parent)


def main():
    s = Scene()
    floor_c = (0.42, 0.45, 0.5)
    wall_c = (0.55, 0.57, 0.62)
    crate_c = (0.75, 0.55, 0.3)
    deck_c = (0.35, 0.5, 0.6)
    ramp_c = (0.45, 0.6, 0.7)
    pillar_c = (0.62, 0.5, 0.65)

    s.add("Environment", comps=[(
        "editor_runtime::components::Environment",
        "(\n          clear_color: " + srgba(0.55, 0.68, 0.82) + ",\n          ambient_color: " + linear(1, 1, 1)
        + ",\n          ambient_brightness: 450.0,\n        )",
    )])
    s.add("Sun", (4, 12, 4), (-0.4247082, 0.33985114, 0.1759199, 0.82047325), comps=[(
        "bevy_light::directional_light::DirectionalLight",
        "(\n          color: " + linear(1, 1, 1) + ",\n          illuminance: 9000.0,\n          shadow_maps_enabled: true,\n          contact_shadows_enabled: false,\n          affects_lightmapped_mesh_diffuse: true,\n          shadow_depth_bias: 0.02,\n          shadow_normal_bias: 1.8,\n        )",
    )])
    s.add("Game Rules", comps=[rules()])

    # ---- the level: a 40 x 40 m walled yard, a raised deck in the middle with two ramps, a ledge
    # along the east wall (a ramp at its south end, a wall jump anywhere else), two tall pillars
    # 2.5 m off the walls (wall-jump chimneys), crates and low walls for cover
    level = s.add("Level")
    s.add("Floor", (0, 0, 0), parent=level, comps=[
        ("editor_runtime::components::MeshPrimitive", "Plane(\n          size: (44.0, 44.0),\n        )"),
        material(*floor_c, rough=0.9), collider()])
    block(s, "Wall North", (0, 2.5, -20.5), (42, 5, 1), wall_c, parent=level)
    block(s, "Wall South", (0, 2.5, 20.5), (42, 5, 1), wall_c, parent=level)
    block(s, "Wall West", (-20.5, 2.5, 0), (1, 5, 42), wall_c, parent=level)
    block(s, "Wall East", (20.5, 2.5, 0), (1, 5, 42), wall_c, parent=level)
    block(s, "Mid Deck", (0, 1, 0), (8, 2, 8), deck_c, parent=level)
    ramp(s, "Ramp North", (0, 0, -12), (0, 2, -4), 3.0, ramp_c, parent=level)
    ramp(s, "Ramp South", (0, 0, 12), (0, 2, 4), 3.0, ramp_c, parent=level)
    block(s, "East Ledge", (18, 3.25, 0), (4, 0.5, 14), deck_c, parent=level)
    ramp(s, "Ledge Ramp", (18, 0, 14), (18, 3.5, 7), 3.5, ramp_c, parent=level)
    block(s, "Pillar NW", (-16.5, 3.5, -16.5), (2, 7, 2), pillar_c, parent=level)
    block(s, "Pillar SE", (16.5, 3.5, 16.5), (2, 7, 2), pillar_c, parent=level)
    crates = [(-9, -6, 0), (9, 6, 0), (-9, 7, 0), (9, -7, 0), (-13, 13, 30), (13, -13, -20)]
    cover = s.add("Cover Points")
    for n, (cx, cz, yaw) in enumerate(crates):
        block(s, f"Crate {n + 1}", (cx, 0.95, cz), (2, 1.9, 2), crate_c, rot=quat_y(yaw), parent=level)
        for k, (dx, dz) in enumerate([(1.9, 0), (-1.9, 0), (0, 1.9), (0, -1.9)]):
            s.add(f"Cover {n + 1}{'abcd'[k]}", (cx + dx, 0, cz + dz), parent=cover, comps=[("arena_test::rules::CoverPoint", "()")])
    block(s, "Low Wall North", (0, 0.6, -15.5), (5, 1.2, 0.6), wall_c, parent=level)
    block(s, "Low Wall South", (0, 0.6, 15.5), (5, 1.2, 0.6), wall_c, parent=level)
    for n, (px, pz) in enumerate([(-13.5, -16.5), (13.5, 16.5)]):
        s.add(f"Cover Pillar {n + 1}", (px, 0, pz), parent=cover, comps=[("arena_test::rules::CoverPoint", "()")])

    # ---- spawn points (the engine's Tag "Respawn"), facing the middle
    spawns = s.add("Spawn Points")
    for n, p in enumerate([(-12, 0.1, -17), (12, 0.1, 17), (-17, 0.1, 12), (14, 0.1, -17)]):
        s.add(f"Spawn {n + 1}", p, quat_y(yaw_facing(p, (0, 0, 0))), parent=spawns, comps=[tag("Respawn")])

    # ---- the fighters: a controller (the game drives it), a capsule body that shows the pose,
    # and one model per weapon (shown while held)
    def make_fighter(name, pos, team, body_c, extra):
        e = s.add(name, pos, quat_y(yaw_facing(pos, (0, 0, 0))), comps=[controller(), fighter(team)] + extra)
        body = s.add("Body", (0, 0.9, 0), parent=e, comps=[
            ("editor_runtime::components::MeshPrimitive", "Capsule(\n          radius: 0.4,\n          length: 1.0,\n        )"),
            material(*body_c, rough=0.5), ("arena_test::rules::FighterVisual", "()")])
        s.add("Visor", (0, 0.55, -0.34), parent=body, comps=[cube(0.48, 0.15, 0.2), material(0.1, 0.1, 0.12, rough=0.3)])
        for wname, size, offset, color in [
            ("Rifle", (0.12, 0.16, 0.8), (0.32, 0.25, -0.45), (0.25, 0.25, 0.28)),
            ("Scatter", (0.18, 0.2, 0.6), (0.32, 0.25, -0.4), (0.45, 0.3, 0.2)),
            ("Rail", (0.1, 0.12, 1.15), (0.32, 0.3, -0.55), (0.3, 0.75, 0.95)),
            ("Blade", (0.05, 0.12, 1.1), (0.4, 0.15, -0.6), (0.85, 0.88, 0.95)),
        ]:
            s.add(f"{wname} Model", offset, parent=body, comps=[cube(*size), material(*color, rough=0.35),
                  ("arena_test::rules::WeaponModel", f"(\n          weapon: \"{wname}\",\n        )")])
        return e

    make_fighter("Player", (-12, 0.1, -17), 0, (0.25, 0.55, 0.9),
                 [("arena_test::rules::PlayerControlled", "(\n          camera: \"Main Camera\",\n        )")])
    bot = make_fighter("Bot", (12, 0.1, 17), 1, (0.85, 0.3, 0.25),
                       [("arena_test::rules::BotBrain", "(\n          skill: 0.5,\n          sight: 60.0,\n          cover_below: 0.35,\n          cover_time: 3.0,\n        )")])
    # (the bot's HP bar follows the bot with a world offset over its head: no "Bot Head" empty)

    # ---- the camera: the engine's third-person camera over the player's right shoulder (aim mode
    # driven by the game for the Rail's zoom); CameraEffects listens for camera impulses
    s.add("Main Camera", (-12, 2.6, -13.5), comps=[
        ("editor_gameplay::camera_fx::CameraEffects",
         "(\n          hdr: false,\n          bloom_intensity: 0.0,\n          tonemapping: TonyMcMapface,\n          exposure_ev100: 9.7,\n          msaa: Sample4,\n          fog: Off,\n          fog_color: "
         + linear(0.35, 0.42, 0.52) + ",\n          fog_start: 10.0,\n          fog_end: 60.0,\n          fog_density: 0.05,\n          fog_sun_color: " + linear(0, 0, 0, 0)
         + ",\n          editor_camera: false,\n          impulse_gain: 1.0,\n        )"),
        ("editor_runtime::components::GameCamera",
         "(\n          primary: true,\n          fov_degrees: 65.0,\n          near: 0.1,\n          far: 500.0,\n          orthographic: false,\n          ortho_height: 10.0,\n          order: 0,\n          two_d: false,\n        )"),
        ("editor_physics::third_person::ThirdPersonCamera",
         "(\n          target: \"Player\",\n          pivot_offset: (0.0, 1.55, 0.0),\n          shoulder_offset: (0.55, 0.1, 0.0),\n          camera_side: 1.0,\n          vertical_arm_length: 0.25,\n          distance: 3.2,\n          min_distance: 1.5,\n          max_distance: 6.0,\n          zoom_per_wheel_line: 0.5,\n          zoom_speed: 4.0,\n          start_pitch_degrees: 8.0,\n          min_pitch_degrees: -60.0,\n          max_pitch_degrees: 65.0,\n          mouse_sensitivity: 0.12,\n          stick_speed_degrees: 180.0,\n          invert_y: false,\n          look_action: \"Look\",\n          zoom_action: \"Zoom\",\n          follow_damping: 0.03,\n          avoid_walls: true,\n          collision_radius: 0.2,\n          lock_cursor: true,\n          aim_action: \"\",\n          aim_fov_degrees: 30.0,\n          aim_distance: 1.6,\n          aim_shoulder_offset: (0.6, 0.15, 0.0),\n          aim_mouse_sensitivity: 0.04,\n          aim_blend_seconds: 0.12,\n        )"),
    ])

    # ---- the HUD (the engine's HudBar / HudText / HudImage; HudSlot says what each shows)
    hud = s.add("HUD")
    s.add("HP Bar", parent=hud, comps=[hud_bar(1, (260, 18), (0.9, 0.2, 0.2), "BottomLeft", (24, 48)), hud_slot("PlayerHp")])
    s.add("SP Bar", parent=hud, comps=[hud_bar(1, (260, 10), (0.3, 0.7, 1.0), "BottomLeft", (24, 30)), hud_slot("PlayerSp")])
    s.add("Charge Bar", parent=hud, comps=[hud_bar(0, (140, 6), (0.4, 0.85, 1.0), "Center", (0, -40), world=(0, 0, 0)), hud_slot("Charge")])
    s.add("Ammo Text", parent=hud, comps=[hud_text("Rifle  30 / 150", 26, (1, 1, 1), "BottomRight", (24, 30)), hud_slot("Ammo")])
    s.add("Score Text", parent=hud, comps=[hud_text("Kills 0   Deaths 0", 20, (1, 1, 1), "TopRight", (24, 20)), hud_slot("Score")])
    s.add("Message Text", parent=hud, comps=[hud_text("", 26, (1, 0.9, 0.5), "TopCenter", (0, 120)), hud_slot("Message")])
    s.add("Crosshair", parent=hud, comps=[hud_image((6, 6), (1, 1, 1, 0.85), "Center"), hud_slot("Crosshair")])
    s.add("Bot HP Bar", parent=hud, comps=[hud_bar(1, (80, 8), (0.9, 0.25, 0.2), "TopLeft", (0, 0), follow="Bot", world=(0, 2.3, 0)), hud_slot("BotHp")])
    s.add("Controls Text", parent=hud, comps=[hud_text(
        "WASD move  Mouse look  LMB fire  RMB zoom (Rail)  R reload  1-4 / Q weapons\n"
        "Space jump  A/D+Space dodge  Space at a wall mid-jump: wall jump  Shift sprint\n"
        "Blade: tap LMB combo, hold LMB heavy, LMB in the air slam",
        15, (0.9, 0.9, 0.9), "TopLeft", (16, 16))])
    s.add("Hit Marker", parent=hud, comps=[hit_marker()])

    # ---- the bot's paths: the engine's NavMeshSurface over the level's colliders, sized for the
    # fighters (radius 0.4, 1.8 tall). While `data` is empty the game bakes it in memory when Play
    # starts (bot.rs); pressing Bake on it in the editor saves arena.navmesh next to the scene.
    # Generate Links: drops off the deck (2 m) and the ledge (3.5 m) become links the bot jumps
    # down; a jump up is only linked when no higher than 1.5 m (the fighters jump 1.6 m), so the
    # deck and the ledge are reached by their ramps (GAPS.md D3).
    s.add("NavMesh Surface", comps=[(
        "editor_runtime::navmesh::NavMeshSurface",
        "(\n          agent_radius: 0.4,\n          agent_height: 1.8,\n          max_slope: 45.0,\n          step_height: 0.4,"
        "\n          cell_size: 0.2,\n          cell_height: 0.1,\n          min_region_area: 2.0,\n          collect: All,"
        "\n          use_geometry: PhysicsColliders,\n          include_layers: [],\n          generate_links: true,"
        "\n          drop_height: 4.0,\n          jump_distance: 1.5,\n          jump_up_height: 1.5,\n          data: \"\",\n        )",
    )])
    s.write(OUT)
    print("wrote", os.path.normpath(OUT), len(s.entities), "objects")


if __name__ == "__main__":
    main()
