#!/usr/bin/env python3
"""Regression smoke test for the editor's `editor.*` remote API.

Exercises every method declared in crates/api_spec (as reported by editor.help)
against a running standalone editor and prints PASS/FAIL per method. Exit code
is non-zero if any check fails or a method was not exercised.

    python tools/api_smoke_test.py --url http://127.0.0.1:15702

What it does to the editor: starts a new scene, spawns and edits objects, plays
and stops, takes a screenshot (<project>/screenshots/), saves a scratch scene
under <project>/assets/scenes/_smoke/, packages the game into <project>/build/
(skip with --skip-build), and finally re-opens the scene that was open at the
start. It refuses to run if that scene has unsaved changes (use --force).
It removes only the scratch files it made (`discard`). Python standard library only.
"""

import argparse
import json
import math
import os
import re
import sys
import time
import traceback
import urllib.error
import urllib.request

URL = "http://127.0.0.1:15702"
# The owner's checked delete tool (it moves things to a trash folder and logs them), when this machine has it.
SAFERM_DIR = os.path.expanduser("~/.claude/tools")


# Scratch files that could not be removed when their check ended (in use by the editor at that moment, or
# refused by the delete tool): [(path, why)]. They are listed at the end; the next run starts by removing them.
left_behind = []


def discard(path):
    """Remove a scratch file or folder this test made (nothing when it is not there).

    One try: a file that cannot go right now stays where it is and is listed in the report. It says
    nothing about the editor, so it does not fail the check it belonged to.
    """
    if not os.path.exists(path):
        return
    try:
        if os.path.isfile(os.path.join(SAFERM_DIR, "saferm.py")):
            if SAFERM_DIR not in sys.path:
                sys.path.insert(0, SAFERM_DIR)
            import saferm
            saferm.remove(os.path.abspath(path))
        elif os.path.isdir(path):
            import shutil
            shutil.rmtree(path)
        else:
            os.remove(path)
    except Exception as e:  # noqa: BLE001 - whatever the reason, it is reported
        left_behind.append((path, f"{type(e).__name__}: {e}"))
_next_id = 0


class RpcError(Exception):
    pass


def rpc(method, params=None, timeout=60):
    global _next_id
    _next_id += 1
    body = {"jsonrpc": "2.0", "id": _next_id, "method": method}
    if params is not None:
        body["params"] = params
    req = urllib.request.Request(
        URL, data=json.dumps(body).encode("utf-8"), headers={"Content-Type": "application/json"}
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        reply = json.loads(resp.read().decode("utf-8"))
    if reply.get("error"):
        raise RpcError(reply["error"].get("message", str(reply["error"])))
    return reply.get("result")


def call(name, params=None):
    method = name if "." in name else "editor." + name
    return rpc(method, params)


def call_err(name, params=None):
    """Call a method that must fail; return the error message."""
    try:
        result = call(name, params)
    except RpcError as e:
        return str(e)
    raise AssertionError(f"{name} {json.dumps(params)} should have failed but returned {json.dumps(result)[:300]}")


# ---------------------------------------------------------------------------
# Result bookkeeping
# ---------------------------------------------------------------------------

passes = {}  # method -> count
failures = {}  # method -> [messages]


def ok(method, cond, what):
    method = method if method.startswith("editor.") else "editor." + method
    if cond:
        passes[method] = passes.get(method, 0) + 1
    else:
        failures.setdefault(method, []).append(what)
        print(f"  FAIL {method}: {what}")
    return cond


def step(method, fn):
    """Run one check block; an exception counts as a failure of `method`."""
    method = method if method.startswith("editor.") else "editor." + method
    try:
        fn()
    except Exception as e:  # noqa: BLE001 - report everything
        failures.setdefault(method, []).append(f"{type(e).__name__}: {e}")
        print(f"  FAIL {method}: {type(e).__name__}: {e}")
        if os.environ.get("SMOKE_TRACE"):
            traceback.print_exc()


def close(a, b, eps=1e-3):
    return all(abs(x - y) <= eps for x, y in zip(a, b)) and len(a) == len(b)


def find_one(name):
    hits = [h for h in call("find", {"name": name}) if h["name"] == name]
    return hits[0] if hits else None


def entity(ref):
    return call("entity", {"entity": ref})


def comp(info, short):
    for c in info["components"]:
        if c["short"] == short:
            return c
    return None


def tree_find(nodes, name):
    for n in nodes:
        if n["name"] == name:
            return n
        hit = tree_find(n.get("children", []), name)
        if hit:
            return hit
    return None


def wait_for(cond, timeout=5.0, interval=0.1):
    end = time.time() + timeout
    while time.time() < end:
        if cond():
            return True
        time.sleep(interval)
    return cond()


# ---------------------------------------------------------------------------
# The test
# ---------------------------------------------------------------------------


def main():
    global URL
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--url", default=os.environ.get("BEVY_EDITOR_URL", URL))
    ap.add_argument("--skip-build", action="store_true", help="do not call editor.build (it copies ~100 MB)")
    ap.add_argument("--force", action="store_true", help="run even if the open scene has unsaved changes")
    args = ap.parse_args()
    URL = args.url

    try:
        methods = call("help")
    except Exception as e:  # noqa: BLE001
        print(f"cannot reach the editor at {URL}: {e}")
        return 2
    all_methods = [m["method"] for m in methods]
    ok("help", len(all_methods) > 30, "help lists the methods")
    ok("help", all(m["implemented"] for m in methods),
       "unimplemented: " + ", ".join(m["method"] for m in methods if not m["implemented"]))

    info = call("info")
    ok("info", info["mode"] == "standalone", f"standalone mode expected, got {info['mode']}")
    ok("info", "port_in_use" in info and info["port_in_use"] is False, "port_in_use is false")
    if info["mode"] != "standalone":
        print("this test needs the standalone editor (bevy-editor --project ...)")
        return 2
    # The session restores the last layout; the checks below look at the Scene view.
    call("show_tab", {"tab": "scene"})
    if info["simulation"] != "Editing":
        call("stop")
        wait_for(lambda: call("info")["simulation"] == "Editing")
        info = call("info")
    if info["unsaved_changes"] and not args.force:
        print("the open scene has unsaved changes; save it first or pass --force")
        return 2
    original_scene = info.get("scene_asset_path")
    project_dir = info["project_dir"]
    assets_dir = os.path.join(project_dir, "assets")
    print(f"editor at {URL}, project {project_dir}, scene {original_scene}")

    # The Rhai scratch scripts go to assets/scripts. A Rust project has no such
    # folder: it is made for the run and removed after it.
    scripts_dir = os.path.join(assets_dir, "scripts")
    made_scripts_dir = not os.path.isdir(scripts_dir)
    os.makedirs(scripts_dir, exist_ok=True)
    try:
        run_checks(args, project_dir, assets_dir, original_scene)
    finally:
        if made_scripts_dir and not os.listdir(scripts_dir):
            discard(scripts_dir)
        # Always leave the editor on the scene it had at the start.
        try:
            if call("info")["simulation"] != "Editing":
                call("stop")
                wait_for(lambda: call("info")["simulation"] == "Editing")
            if original_scene:
                call("open_scene", {"path": original_scene})
                info = call("info")
                ok("open_scene", info["scene_asset_path"] == original_scene and not info["unsaved_changes"],
                   "original scene re-opened")
        except Exception as e:  # noqa: BLE001
            failures.setdefault("editor.open_scene", []).append(f"restoring the original scene: {e}")

    # Report
    print()
    bad = 0
    for m in all_methods:
        if m in failures:
            bad += 1
            print(f"FAIL  {m}  ({passes.get(m, 0)} ok, {len(failures[m])} failed: {failures[m][0]})")
        elif passes.get(m, 0) == 0:
            bad += 1
            print(f"FAIL  {m}  (not exercised)")
        else:
            print(f"PASS  {m}  ({passes[m]} checks)")
    # A check block named after something that is not an API method (a whole
    # scenario) failed: it is in no row above, and it fails the run all the same.
    other = sorted(m for m in failures if m not in all_methods)
    for m in other:
        print(f"FAIL  {m}  ({len(failures[m])} failed: {failures[m][0]})")
    for path, why in left_behind:
        print(f"LEFT  {path}  (a scratch file that could not be removed: {why[:160]})")
    print()
    print(f"{len(all_methods) - bad}/{len(all_methods)} methods passed" + (f", {len(other)} other check(s) failed" if other else ""))
    return 1 if bad or other else 0


def run_checks(args, project_dir, assets_dir, original_scene):
    # The 3D checks below expect the 3D Scene view (a session may have kept 2D).
    call("camera", {"two_d": False})

    # --- scenes -----------------------------------------------------------
    def scenes():
        lst = call("list_scenes")
        ok("list_scenes", isinstance(lst, list), "returns a list")
        if original_scene:
            ok("list_scenes", original_scene in lst, f"{original_scene} listed")
    step("list_scenes", scenes)

    # --- project settings (project.ron) --------------------------------------
    def project_settings():
        path = os.path.join(project_dir, "project.ron")
        original = open(path, encoding="utf-8", newline="").read()
        got = call("project_settings")
        s = got["settings"]
        ok("project_settings", os.path.samefile(got["file"], path) and s["startup_scene"] in got["scenes"],
           f"settings {s}")
        try:
            r = call("set_project_settings", {"window_width": s["window_width"] + 16})
            ok("set_project_settings", r["changed"] == ["window_width"] and r["notes"], f"{r}")
            ok("set_project_settings", call("project_settings")["settings"]["window_width"] == s["window_width"] + 16,
               "the new width is used")
            err = call_err("set_project_settings", {"startup_scene": "scenes/_no_such_scene.scn.ron"})
            ok("set_project_settings", "startup_scene" in err, f"a missing scene is refused: {err}")
            err = call_err("set_project_settings", {"window_size": 3})
            ok("set_project_settings", "unknown setting" in err, f"an unknown key is refused: {err}")
            r = call("set_project_settings", {"window_width": s["window_width"]})
            ok("set_project_settings", r["changed"] == ["window_width"], "set back")
            acts = call("input_actions")
            jump = [a for a in acts["actions"] if a["name"] == "Jump"]
            ok("input_actions", jump and {"Key": "Space"} in jump[0]["bindings"] and jump[0]["pressed"] is False,
               f"Unity's default actions: {[a['name'] for a in acts['actions']]}")
            moved = [dict(a, bindings=[{"Key": "KeyJ"}]) if a["name"] == "Jump" else a for a in s["input"]["actions"]]
            r = call("set_project_settings", {"input": {"actions": moved}})
            ok("set_project_settings", r["changed"] == ["input"] and
               [a for a in call("input_actions")["actions"] if a["name"] == "Jump"][0]["bindings"] == [{"Key": "KeyJ"}],
               f"rebinding Jump reaches the running actions: {r['changed']}")
            err = call_err("set_project_settings", {"input": {"actions": moved + [moved[0]]}})
            ok("set_project_settings", "two input actions" in err, f"a duplicate action name is refused: {err}")
            r = call("set_project_settings", {"input": s["input"]})
            ok("set_project_settings", r["changed"] == ["input"], "input set back")
            # Another program edits the file: the OS tells the editor (file watcher).
            edited = open(path, encoding="utf-8", newline="").read()
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write(edited.replace(f"window_width: {s['window_width']}", f"window_width: {s['window_width'] + 32}"))
            ok("refresh", wait_for(lambda: call("project_settings")["settings"]["window_width"] == s["window_width"] + 32, 5),
               "the file watcher adopts an outside edit")
            r = call("refresh")
            ok("refresh", r["project_settings_changed"] == [], f"refresh finds nothing left to read: {r}")
        finally:
            # The file as it was, read again.
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write(original)
            call("refresh")
    step("project_settings", project_settings)

    # --- assets: move / rename / delete, references follow --------------------
    def asset_ops():
        import shutil
        d = os.path.join(assets_dir, "_smoke_ops")
        os.makedirs(d, exist_ok=True)
        shutil.copyfile(os.path.join(assets_dir, "textures", "checker.png"), os.path.join(d, "tex.png"))
        ref = os.path.join(d, "ref.scn.ron")
        with open(ref, "w", encoding="utf-8", newline="\n") as f:
            f.write('// texture: "_smoke_ops/tex.png"\n(resources: {}, entities: {})\n')
        with open(os.path.join(d, "s.rhai"), "w", encoding="utf-8", newline="\n") as f:
            f.write("fn update(dt) {}\n")
        cube = call("spawn", {"kind": "cube", "name": "SmokeOpsCube", "position": [0, -50, 0]})["id"]
        moved_to = None
        try:
            call("add_component", {"entity": cube, "component": "Script", "value": {"path": "_smoke_ops/s.rhai"}})
            u = call("asset_uses", {"path": "_smoke_ops/tex.png"})
            ok("asset_uses", u["used_by"] == ["_smoke_ops/ref.scn.ron"], f"the scene file uses the texture: {u}")
            r = call("move_asset", {"from": "_smoke_ops/tex.png", "to": "_smoke_ops/sub/tex2.png"})
            text = open(ref, encoding="utf-8").read()
            ok("move_asset", r["rewritten"] == ["_smoke_ops/ref.scn.ron"] and '"_smoke_ops/sub/tex2.png"' in text,
               f"a move rewrites the reference: {r}")
            ok("move_asset", os.path.isfile(os.path.join(d, "sub", "tex2.png")) and not os.path.exists(os.path.join(d, "tex.png")),
               "the file moved")
            r = call("move_asset", {"from": "_smoke_ops/sub", "to": "_smoke_ops/sub2"})
            ok("move_asset", '"_smoke_ops/sub2/tex2.png"' in open(ref, encoding="utf-8").read(), f"a folder move rewrites the prefix: {r}")
            # The move and its rewrites are one undo step; redo moves it again.
            u = call("undo")
            ok("move_asset", '"_smoke_ops/sub/tex2.png"' in open(ref, encoding="utf-8").read()
               and os.path.isdir(os.path.join(d, "sub")) and not os.path.exists(os.path.join(d, "sub2")), f"undo moved it back: {u}")
            call("redo")
            ok("move_asset", '"_smoke_ops/sub2/tex2.png"' in open(ref, encoding="utf-8").read()
               and os.path.isdir(os.path.join(d, "sub2")), "redo moved it again")
            r = call("move_asset", {"from": "_smoke_ops/s.rhai", "to": "_smoke_ops/s2.rhai"})
            comps = call("entity", {"entity": cube})["components"]
            paths = [c.get("value", {}).get("path") for c in comps if "Script" in (c.get("type") or c.get("name") or "")] \
                if isinstance(comps, list) else [v.get("path") for k, v in comps.items() if k.endswith("Script")]
            ok("move_asset", r["objects"] == 1 and paths == ["_smoke_ops/s2.rhai"], f"the open scene's object follows: {r} {paths}")
            for bad, want in [({"from": "_smoke_ops", "to": "_smoke_ops/inner"}, "into itself"),
                              ({"from": "_smoke_ops/s2.rhai", "to": "_smoke_ops/ref.scn.ron"}, "already exists"),
                              ({"from": "_smoke_ops/s2.rhai", "to": "../outside.rhai"}, "inside assets")]:
                ok("move_asset", want in call_err("move_asset", bad), f"refused: {bad}")
            call("remove_component", {"entity": cube, "component": "Script"})
            r = call("delete_asset", {"path": "_smoke_ops"})
            moved_to = r["moved_to"]
            ok("delete_asset", os.path.isdir(moved_to) and not os.path.exists(d) and ".editor" in moved_to,
               f"deleted into .editor/deleted: {r}")
        finally:
            call("delete", {"entity": cube})
            # The test's own files (kept under .editor/deleted by the delete).
            if moved_to and os.sep + ".editor" + os.sep + "deleted" + os.sep in moved_to:
                discard(os.path.dirname(moved_to))
            if os.path.isdir(d):
                discard(d)
    step("move_asset", asset_ops)

    # --- UI objects (GameObject > UI) and their layout ------------------------
    def ui_objects():
        b = call("spawn", {"kind": "ui_button"})
        canvas = (entity(b["id"])["parent"] or {}).get("id")
        try:
            ok("spawn", canvas is not None and comp(entity(canvas), "UiCanvas") is not None,
               "a UI kind makes a Canvas when there is none and goes under it")
            info = entity(b["id"])
            ok("spawn", all(comp(info, c) for c in ["RectTransform", "UiImage", "UiButton"]), "ui_button's components")
            t = call("spawn", {"kind": "ui_text", "parent": b["id"]})
            ok("spawn", (entity(t["id"])["parent"] or {}).get("id") == b["id"], "a UI kind goes under a UI parent")
            nav = lambda: [n.get("navigable") for n in call("ui_layout")["nodes"] if n["id"] == b["id"]]
            ok("ui_layout", wait_for(lambda: nav() == [True], timeout=5), f"an interactable button is a navigation target: {nav()}")
            call("set_component", {"entity": b["id"], "component": "UiButton", "value": {"interactable": False}})
            ok("ui_layout", wait_for(lambda: nav() == [False], timeout=5), f"a disabled one is not: {nav()}")
            ok("ui_layout", "focus" in call("ui_layout"), "reports the UI focus")
            call("set_view", {"view": "game"})
            laid_out = lambda: [n for n in call("ui_layout")["nodes"] if n["id"] == b["id"] and n["rect"][2] > 0]
            lay = laid_out() if wait_for(lambda: bool(laid_out()), timeout=5) else []
            if lay:
                n = lay[0]
                ok("ui_layout", abs(n["rect"][2] / n["rect"][3] - 4.0) < 0.05 and n["window_rect"] is not None,
                   f"the 320x80 button is laid out and on screen: {n}")
            else:
                # No game camera in this scene: the canvas stays hidden.
                lst = call("ui_layout", {"name": "Button"})["nodes"]
                ok("ui_layout", any(x["id"] == b["id"] for x in lst), f"the button is listed: {lst}")
        finally:
            call("set_view", {"view": "scene"})
            if canvas is not None:
                call("delete", {"entity": canvas})
    step("ui_layout", ui_objects)

    def new_scene():
        r = call("new_scene")
        ok("new_scene", r.get("ok") is True, "ok")
        info = call("info")
        ok("new_scene", info["scene_path"] is None and info["undo_steps"] == 0, "fresh untitled scene, empty history")
        names = [h["name"] for h in call("find", {})]
        ok("new_scene", "Ground" in names and "Sun" in names, f"default objects present: {names}")
    step("new_scene", new_scene)

    # --- spawning ---------------------------------------------------------
    ids = {}

    def spawn():
        r = call("spawn", {"kind": "cube", "name": "SmokeCube", "position": [0, 0.5, 0], "color": "red"})
        ok("spawn", r["name"] == "SmokeCube" and isinstance(r["id"], int), "cube spawned")
        ids["cube"] = r["id"]
        ids["sphere"] = call("spawn", {"kind": "sphere", "name": "SmokeSphere", "position": [2, 0.5, 0], "color": [0.2, 0.9, 0.3]})["id"]
        ids["lamp"] = call("spawn", {"kind": "point_light", "name": "SmokeLamp", "position": [0, 3, 1], "color": "#ffddaa"})["id"]
        ids["group"] = call("spawn", {"kind": "empty", "name": "SmokeGroup", "position": [0, 0, -2]})["id"]
        ids["cyl"] = call("spawn", {"kind": "cylinder", "name": "SmokeCylinder", "parent": "SmokeGroup", "position": [1, 0.5, 0]})["id"]
        info = call("info")
        ok("spawn", [s["name"] for s in info["selection"]] == ["SmokeCylinder"], "new entity selected")
        ok("spawn", info["undo_steps"] == 5, f"one undo step per spawn (got {info['undo_steps']})")
        e = entity("SmokeGroup/SmokeCylinder")
        ok("spawn", e["parent"]["name"] == "SmokeGroup", "spawned under parent, path reference works")
        ok("spawn", "unknown kind" in call_err("spawn", {"kind": "dragon"}), "unknown kind error")
    step("spawn", spawn)

    # --- find / tree / entity ----------------------------------------------
    def find():
        hits = call("find", {"name": "smoke"})
        ok("find", len(hits) == 5, f"5 Smoke* entities (got {len(hits)})")
        ok("find", all("path" in h for h in hits), "results carry paths")
        lights = call("find", {"component": "PointLight"})
        ok("find", [h["name"] for h in lights] == ["SmokeLamp"], f"by component: {lights}")
        ok("find", len(call("find", {"name": "smoke", "limit": 2})) == 2, "limit")
        msg = call_err("find", {"component": "PointLigth"})
        ok("find", "PointLight" in msg, f"typo suggestion: {msg}")
    step("find", find)

    def tree():
        t = call("scene_tree", {"components": True})
        group = tree_find(t["entities"], "SmokeGroup")
        ok("scene_tree", group is not None and [c["name"] for c in group["children"]] == ["SmokeCylinder"], "hierarchy nested")
        cube = tree_find(t["entities"], "SmokeCube")
        ok("scene_tree", cube is not None and "MeshPrimitive" in cube["components"], "component names")
        ok("scene_tree", t["truncated"] is False and t["count"] == t["total"], "not truncated")
        small = call("scene_tree", {"max_entities": 2})
        ok("scene_tree", small["truncated"] is True and small["count"] == 2, "max_entities truncates")
        big = call("scene_tree", {"all": True, "max_entities": 50})
        ok("scene_tree", big["total"] > t["total"] and big["count"] <= 50, "all=true includes engine entities")
    step("scene_tree", tree)

    def ent():
        e = entity("SmokeCube")
        ok("entity", e["id"] == ids["cube"] and e["name"] == "SmokeCube", "id/name")
        prim = comp(e, "MeshPrimitive")
        ok("entity", prim is not None and prim["saved"] and "Cube" in prim["value"], f"MeshPrimitive value {prim}")
        ok("entity", close(e["transform"]["position"], [0, 0.5, 0]), "transform summary")
        ok("entity", e["scene_entity"] is True, "scene entity")
        ok("entity", entity(ids["cube"])["name"] == "SmokeCube", "lookup by numeric id")
        ok("entity", "no entity named" in call_err("entity", {"entity": "NoSuchThing"}), "unknown entity error")
    step("entity", ent)

    # --- transform / rename ----------------------------------------------------
    def transform():
        r = call("set_transform", {"entity": "SmokeSphere", "position": [2, 1, 0], "rotation": [0, 45, 0], "scale": 1.5})
        ok("set_transform", close(r["position"], [2, 1, 0]) and close(r["rotation"], [0, 45, 0]) and close(r["scale"], [1.5] * 3), f"absolute {r}")
        r = call("set_transform", {"entity": "SmokeSphere", "position": [0, 1, 0], "relative": True})
        ok("set_transform", close(r["position"], [2, 2, 0]), f"relative {r}")
        r = call("set_transform", {"entity": "SmokeSphere", "position": [2, 0.5, 0], "scale": 1, "look_at": [2, 0.5, -5]})
        ok("set_transform", close(r["rotation"], [0, 0, 0], 1e-2), f"look_at -Z keeps identity rotation {r}")
    step("set_transform", transform)

    def rename():
        r = call("rename", {"entity": "SmokeSphere", "name": "SmokeBall"})
        ok("rename", r["name"] == "SmokeBall" and r["id"] == ids["sphere"], "renamed")
        ok("rename", find_one("SmokeBall") is not None and find_one("SmokeSphere") is None, "find sees the new name")
    step("rename", rename)

    # --- components ------------------------------------------------------------
    def set_component():
        before = comp(entity("SmokeLamp"), "PointLight")["value"]
        r = call("set_component", {"entity": "SmokeLamp", "component": "PointLight", "value": {"intensity": 123456}})
        v = r["value"]
        ok("set_component", v["intensity"] == 123456 and v["range"] == before["range"], "merge keeps other fields")
        r = call("set_component", {"entity": "SmokeLamp", "component": "PointLight", "value": {"color": "#00ff00"}})
        col = r["value"]["color"]
        ok("set_component", "Srgba" in col and abs(col["Srgba"]["green"] - 1) < 1e-4 and col["Srgba"]["red"] == 0, f"color shorthand {col}")
        r = call("set_component", {"entity": "SmokeBall", "component": "MeshPrimitive", "value": {"radius": 0.8}})
        ok("set_component", list(r["value"]) == ["Sphere"] and abs(r["value"]["Sphere"]["radius"] - 0.8) < 1e-5,
           f"enum payload merge {r['value']}")
        r = call("set_component", {"entity": "SmokeBall", "component": "MeshPrimitive", "value": {"Cube": {"size": [1, 2, 1]}}})
        ok("set_component", "Cube" in r["value"], "enum variant switch")
        call("set_component", {"entity": "SmokeBall", "component": "MeshPrimitive", "value": {"Sphere": {"radius": 0.5}}})
        r = call("set_component", {"entity": "SmokeBall", "component": "Rotator", "value": {"degrees_per_second": 45}, "merge": False})
        ok("set_component", r["inserted"] and r["value"]["degrees_per_second"] == 45 and close(r["value"]["axis"], [0, 1, 0]), f"insert missing with defaults {r}")
        msg = call_err("set_component", {"entity": "SmokeLamp", "component": "PointLigth", "value": {}})
        ok("set_component", "Did you mean" in msg and "PointLight" in msg, f"unknown type suggestion: {msg}")
        msg = call_err("set_component", {"entity": "SmokeLamp", "component": "PointLight", "value": {"intensity": "bright"}})
        ok("set_component", "Expected format" in msg, f"bad value explains format: {msg[:200]}")
        r = call("set_component", {"entity": "SmokeBall", "component": "Transform", "value": {"translation": [3, 0.5, 0]}})
        ok("set_component", close(r["value"]["translation"], [3, 0.5, 0]) and close(r["value"]["scale"], [1, 1, 1]), "Transform partial")
    step("set_component", set_component)

    def add_component():
        r = call("add_component", {"entity": "SmokeCube", "component": "Rotator", "value": {"degrees_per_second": 180}})
        ok("add_component", r["value"]["degrees_per_second"] == 180 and close(r["value"]["axis"], [0, 1, 0]), f"value merged over default {r}")
        ok("add_component", "already has" in call_err("add_component", {"entity": "SmokeCube", "component": "Rotator"}), "duplicate add error")
        r = call("add_component", {"entity": "SmokeGroup", "component": "editor_runtime::components::Oscillator"})
        ok("add_component", r["value"]["amplitude"] == 0.5, "full type path + default")
    step("add_component", add_component)

    def remove_component():
        r = call("remove_component", {"entity": "SmokeCube", "component": "Rotator"})
        ok("remove_component", r["removed"].endswith("Rotator"), "removed")
        ok("remove_component", comp(entity("SmokeCube"), "Rotator") is None, "gone")
        ok("remove_component", "has no" in call_err("remove_component", {"entity": "SmokeCube", "component": "Rotator"}), "missing error")
        call("remove_component", {"entity": "SmokeGroup", "component": "Oscillator"})
    step("remove_component", remove_component)

    def component_types():
        lst = call("component_types")
        names = {t["name"]: t for t in lst}
        ok("component_types", "Rotator" in names and names["Rotator"]["category"] == "Behaviour", "scene components with category")
        ok("component_types", names["Rotator"]["default"]["degrees_per_second"] == 90, "default value")
        f = call("component_types", {"filter": "pointlight"})
        ok("component_types", [t["name"] for t in f] == ["PointLight"], f"filter {f}")
        a = call("component_types", {"all": True, "filter": "camera"})
        ok("component_types", any(t["name"] == "Camera" for t in a), "all=true lists engine types")
    step("component_types", component_types)

    def set_material():
        r = call("set_material", {"entity": "SmokeCube", "color": "#2060ff", "metallic": 0.5, "roughness": 0.3,
                                  "emissive": "orange", "emissive_strength": 2})
        m = r["material"]
        ok("set_material", m["color"]["hex"].lower().startswith("#2060ff") and m["metallic"] == 0.5 and m["roughness"] == 0.3, f"{m}")
        ok("set_material", r["saved_in_scene"] is True, "edits the saved MaterialSpec")
        spec = comp(entity("SmokeCube"), "MaterialSpec")["value"]
        ok("set_material", spec["emissive_strength"] == 2.0, "MaterialSpec updated")
        call("set_material", {"entity": "SmokeCube", "emissive": "black", "emissive_strength": 1})
        r = call("set_material", {"entity": "SmokeBall", "color": [1, 1, 1, 0.5]})
        ok("set_material", r["material"]["transparent"] is True, "alpha < 1 turns transparency on")
        ok("set_material", "no StandardMaterial" in call_err("set_material", {"entity": "SmokeGroup", "color": "red"}), "error for non-mesh")
        ok("set_material", "nothing to change" in call_err("set_material", {"entity": "SmokeCube"}), "error for no properties")
    step("set_material", set_material)

    def edit_material_file():
        # A throwaway copy of a sample material, removed again below.
        rel = "materials/_smoke_test.material.ron"
        src = os.path.join(assets_dir, "materials", "gold.material.ron")
        dst = os.path.join(assets_dir, *rel.split("/"))
        with open(src, encoding="utf-8", newline="") as f:
            original = "// smoke test copy: comments must survive undo\n" + f.read()
        with open(dst, "w", encoding="utf-8", newline="") as f:
            f.write(original)
        try:
            steps = call("info")["undo_steps"]
            r = call("edit_material_file", {"path": rel, "color": "#20ff60", "roughness": 0.9})
            ok("edit_material_file", r["material"]["color"]["hex"].lower().startswith("#20ff60") and r["material"]["roughness"] == 0.9, f"{r}")
            with open(dst, encoding="utf-8", newline="") as f:
                written = f.read()
            ok("edit_material_file", written != original and "0.9" in written, "file written at once")
            ok("edit_material_file", call("info")["undo_steps"] == steps + 1, "one undo step")
            u = call("undo")
            with open(dst, encoding="utf-8", newline="") as f:
                ok("edit_material_file", f.read() == original, f"undo ({u}) restored the exact file, comment included")
            call("redo")
            with open(dst, encoding="utf-8", newline="") as f:
                ok("edit_material_file", f.read() == written, "redo wrote the edit again")
            call("undo")
            ok("edit_material_file", "not a material" in call_err("edit_material_file", {"path": "scenes/x.scn.ron", "color": "red"}), "wrong file type error")
            ok("edit_material_file", "nothing to change" in call_err("edit_material_file", {"path": rel}), "no properties error")
        finally:
            if os.path.exists(dst):
                discard(dst)
    step("edit_material_file", edit_material_file)

    # --- hierarchy ---------------------------------------------------------------
    def duplicate():
        r = call("duplicate", {"entity": "SmokeGroup"})
        ok("duplicate", len(r["ids"]) == 1, f"one copy {r}")
        copy = entity(r["ids"][0])
        ok("duplicate", copy["name"] != "SmokeGroup" and copy["name"].startswith("SmokeGroup"), f"unique name {copy['name']}")
        ok("duplicate", [c["name"] for c in copy["children"]][:1] and copy["children"][0]["name"].startswith("SmokeCylinder"), "children copied")
        sel = call("info")["selection"]
        ok("duplicate", [s["id"] for s in sel] == r["ids"], "copies selected")
        call("delete", {"entity": r["ids"][0]})
    step("duplicate", duplicate)

    def prefabs():
        # Work on a copy so the rest of the test keeps SmokeGroup as it was.
        copy_id = call("duplicate", {"entity": "SmokeGroup"})["ids"][0]
        r = call("create_prefab", {"entity": copy_id})
        path, inst = r["path"], r["instance"]
        file = os.path.join(assets_dir, *path.split("/"))
        try:
            ok("create_prefab", path.startswith("prefabs/") and path.endswith(".scn.ron"), f"prefab path {path}")
            ok("create_prefab", os.path.isfile(file), "prefab file written")
            ok("create_prefab", comp(entity(inst["id"]), "Prefab") is not None, "replaced by an instance")
            # The instance holds the prefab's root object, which holds the cylinder.
            def spawned():
                kids = entity(inst["id"])["children"]
                return len(kids) == 1 and any(c["name"].startswith("SmokeCylinder") for c in entity(kids[0]["id"])["children"])
            ok("create_prefab", wait_for(spawned), "instance spawns the prefab's objects")
            ok("create_prefab", "already a prefab" in call_err("create_prefab", {"entity": inst["id"]}), "error for an instance")
            r = call("unpack_prefab", {"entity": inst["id"]})
            unpacked = r["unpacked"]
            ok("unpack_prefab", unpacked["name"] == inst["name"], f"keeps the instance's name {unpacked}")
            ok("unpack_prefab", find_one(inst["name"]) is not None and "error" not in json.dumps(find_one(inst["name"])), "findable by name")
            info = entity(unpacked["id"])
            ok("unpack_prefab", comp(info, "Prefab") is None, "no Prefab component")
            ok("unpack_prefab", any(c["name"].startswith("SmokeCylinder") for c in info["children"]), "original children, no extra level")
            ok("unpack_prefab", "not a prefab" in call_err("unpack_prefab", {"entity": unpacked["id"]}), "error when not an instance")
            # A file name of the caller's choice, inside the assets folder only.
            ok("create_prefab", "inside the assets" in call_err("create_prefab", {"entity": unpacked["id"], "path": "../SmokeEscape"}),
               "a path outside assets is refused")
            named = call("create_prefab", {"entity": unpacked["id"], "path": "prefabs/SmokeNamed"})
            named_path = named["path"]
            ok("create_prefab", named_path == "prefabs/SmokeNamed.scn.ron" and os.path.isfile(os.path.join(assets_dir, "prefabs", "SmokeNamed.scn.ron")),
               f"named prefab {named_path}")
            call("delete", {"entity": named["instance"]["id"]})
        finally:
            # The test's own prefab files (never anything else).
            for p in (path, "prefabs/SmokeNamed.scn.ron"):
                f = os.path.join(assets_dir, *p.split("/"))
                if p.startswith("prefabs/Smoke") and os.path.isfile(f):
                    discard(f)
    step("create_prefab", prefabs)

    def prefab_overrides():
        # A throwaway prefab made from a copy of SmokeGroup, removed below.
        copy_id = call("duplicate", {"entity": "SmokeGroup"})["ids"][0]
        since = call("logs", {"limit": 1})["next_seq"]
        r = call("create_prefab", {"entity": copy_id})
        path, inst = r["path"], r["instance"]["id"]
        file = os.path.join(assets_dir, *path.split("/"))
        # The file watcher hot-reloads the new prefab (respawning the instance's children)
        # a moment after it is written: take entity ids after that.
        stem = path.split("/")[-1]
        if wait_for(lambda: any(stem in e["message"] for e in call("logs", {"since": since, "filter": "Reloaded"})["entries"]), 10):
            time.sleep(0.5)  # the scene spawner respawns the children a frame or two after the reload
        try:
            def cylinder():
                try:
                    kids = entity(inst)["children"]
                    if len(kids) != 1:
                        return None
                    return next((c for c in entity(kids[0]["id"])["children"] if c["name"].startswith("SmokeCylinder")), None)
                except RpcError:
                    return None  # respawning right now
            # Spawned, and not respawned again by a late hot reload (slow frames):
            # the same cylinder a second apart.
            def settled():
                a = cylinder()
                time.sleep(1.0)
                b = cylinder()
                return a is not None and b is not None and a["id"] == b["id"]
            ok("prefab_overrides", wait_for(settled, 20), "instance spawned")
            time.sleep(0.3)  # let the baseline settle
            r = call("prefab_overrides", {"entity": inst})
            ok("prefab_overrides", r["overrides"] == [] and r["prefab"] == path, f"fresh instance has none {r}")
            cyl = cylinder()["id"]
            call("set_transform", {"entity": cyl, "position": [0, 3, 0]})
            r = call("prefab_overrides", {"entity": cyl})
            names = [(o["object"].split("/")[-1], o["component"]) for o in r["overrides"]]
            ok("prefab_overrides", len(names) == 1 and names[0][1] == "Transform" and names[0][0].startswith("SmokeCylinder"), f"edit recorded {names}")
            call("undo")
            ok("prefab_overrides", call("prefab_overrides", {"entity": inst})["overrides"] == [], "undo removes it")
            call("redo")
            pos = lambda: comp(entity(cyl), "Transform")["value"]["translation"]
            ok("prefab_overrides", wait_for(lambda: close(pos(), [0, 3, 0], 1e-3)), "redo puts the value back")
            r = call("prefab_overrides", {"entity": inst, "action": "revert"})
            ok("prefab_overrides", r["reverted"] == 1 and r["overrides"] == [], f"revert {r}")
            ok("prefab_overrides", wait_for(lambda: not close(pos(), [0, 3, 0], 1e-3)), "reverted to the prefab's value")
            call("set_transform", {"entity": cyl, "position": [0, 4, 0]})
            with open(file, encoding="utf-8") as f:
                before = f.read()
            since = call("logs", {"limit": 1})["next_seq"]
            r = call("prefab_overrides", {"entity": inst, "action": "apply"})
            with open(file, encoding="utf-8") as f:
                after = f.read()
            ok("prefab_overrides", r["applied_to"] == path and r["overrides"] == [] and after != before and "4.0" in after, "apply wrote the prefab file")
            ok("prefab_overrides", "unknown action" in call_err("prefab_overrides", {"entity": inst, "action": "explode"}), "bad action error")
            ok("prefab_overrides", "not a prefab instance" in call_err("prefab_overrides", {"entity": "SmokeCube"}), "not an instance error")
            # Added and deleted objects are overrides too (after Apply's file write reloads the prefab).
            if wait_for(lambda: any(stem in e["message"] for e in call("logs", {"since": since, "filter": "Reloaded"})["entries"]), 3):
                time.sleep(0.6)
            ok("prefab_overrides", wait_for(lambda: cylinder() is not None), "instance respawned after apply")
            merged = entity(inst)["children"][0]["id"]
            added = call("spawn", {"kind": "empty", "name": "SmokeAdded", "parent": inst})["id"]
            ok("prefab_overrides", wait_for(lambda: entity(added)["parent"]["id"] == merged), "an object put on the instance goes under its root object")
            call("delete", {"entity": cylinder()["id"]})
            r = call("prefab_overrides", {"entity": inst})
            ok("prefab_overrides", [a["entity"]["name"] for a in r["added_objects"]] == ["SmokeAdded"] and len(r["removed_objects"]) == 1
               and r["removed_objects"][0].split("/")[-1].startswith("SmokeCylinder"), f"added + removed listed {r['added_objects']} {r['removed_objects']}")
            call("undo")
            ok("prefab_overrides", wait_for(lambda: cylinder() is not None) and call("prefab_overrides", {"entity": inst})["removed_objects"] == [], "undo brings the deleted object back")
            r = call("prefab_overrides", {"entity": inst, "action": "revert"})
            ok("prefab_overrides", wait_for(lambda: find_one("SmokeAdded") is None) and call("prefab_overrides", {"entity": inst})["added_objects"] == [], "revert removes the added object")
            call("delete", {"entity": inst})
        finally:
            if path.startswith("prefabs/Smoke") and os.path.isfile(file):
                discard(file)
    step("prefab_overrides", prefab_overrides)

    def prefab_mode_and_variants():
        # A throwaway prefab and variant (files removed below): the base is a
        # cube; the variant makes it red; then the base is opened in Prefab
        # Mode, scaled and turned blue: the plain instance gets both, the
        # variant instance the scale but keeps its red.
        cube = call("spawn", {"kind": "cube", "name": "SmokePrefabCube", "position": [0, 0.5, -6]})["id"]
        call("set_material", {"entity": cube, "color": "#808080"})
        r = call("create_prefab", {"entity": cube, "path": "prefabs/SmokeModeBase"})
        base, inst = r["path"], r["instance"]["id"]
        vpath = "prefabs/SmokeModeBase Variant.scn.ron"
        v2path = "prefabs/SmokeModeBase Variant 2.scn.ron"
        files = [os.path.join(assets_dir, *p.split("/")) for p in (base, vpath, v2path)]

        def color(e):
            return comp(entity(e), "MaterialSpec")["value"]["base_color"]["Srgba"]

        def is_red(e):
            c = color(e)
            return c["red"] > 0.9 and c["blue"] < 0.1

        def is_blue(e):
            c = color(e)
            return c["blue"] > 0.9 and c["red"] < 0.1

        def scale(e):
            return comp(entity(e), "Transform")["value"]["scale"]

        def leaf(ref, depth):
            # The object `depth` levels under ref through first children (None while it respawns).
            try:
                e = ref
                for _ in range(depth):
                    kids = entity(e)["children"]
                    if not kids:
                        return None
                    e = kids[0]["id"]
                return e
            except RpcError:
                return None

        try:
            ok("prefab_stage", call("prefab_stage")["context"] == "scene", "starts in the scene")
            ok("prefab_close", "no prefab is open" in call_err("prefab_close", {}), "close without a prefab")
            ok("prefab_open", "does not exist" in call_err("prefab_open", {"path": "prefabs/NoSuchPrefab"}), "missing file error")

            # A variant of the base.
            r = call("prefab_create_variant", {"base": base})
            ok("prefab_create_variant", r["path"] == vpath and r["is_variant"] and r["base"] == base, f"variant {r}")
            ok("prefab_create_variant", "already exists" in call_err("prefab_create_variant", {"base": base, "path": vpath}), "taken path error")
            ok("prefab_variant_info", call("prefab_variant_info", {"path": base})["is_variant"] is False, "the base is no variant")

            # Make the variant red in Prefab Mode (Auto Save writes the file).
            steps_before = call("info")["undo_steps"]
            r = call("prefab_open", {"path": vpath})
            ok("prefab_open", r["context"] == "prefab" and r["prefab"] == vpath and r["breadcrumb"][-1] == "SmokeModeBase Variant", f"open {r}")
            ok("prefab_open", wait_for(lambda: find_one("SmokePrefabCube") is not None, 10), "the base spawns inside the variant")
            ok("prefab_open", find_one("SmokeCube") is None, "the scene's objects are put away")
            call("set_material", {"entity": "SmokePrefabCube", "color": "#ff0000"})
            info = call("prefab_variant_info", {"path": vpath})
            ok("prefab_variant_info", any(o["component"] == "MaterialSpec" for o in info["overrides"]), f"the variant's override saved {info}")
            r = call("prefab_close", {})
            ok("prefab_close", r["context"] == "scene", f"back in the scene {r}")
            ok("prefab_close", find_one("SmokeCube") is not None and call("info")["undo_steps"] == steps_before, "the scene and its undo history are back")

            # A variant instance next to the plain one (an unsaved scene change).
            vinst = call("spawn", {"kind": "prefab", "path": vpath, "name": "SmokeVariantInst", "position": [2, 0.5, -6]})["id"]
            ok("prefab_create_variant", wait_for(lambda: leaf(vinst, 2) is not None and is_red(leaf(vinst, 2)), 10), "a variant instance is the base plus the variant's override")

            # Edit the base in Prefab Mode with Auto Save off: change, Save, close.
            ok("prefab_stage", call("prefab_stage", {"auto_save": False})["auto_save"] is False, "auto save off")
            call("prefab_open", {"path": base})
            ok("prefab_open", wait_for(lambda: find_one("SmokePrefabCube") is not None, 5) and find_one("SmokeVariantInst") is None, "only the base shows")
            call("set_transform", {"entity": "SmokePrefabCube", "scale": [1, 2, 1]})
            call("set_material", {"entity": "SmokePrefabCube", "color": "#0000ff"})
            ok("prefab_stage", call("prefab_stage")["dirty"] is True, "unsaved changes")
            ok("prefab_close", "unsaved" in call_err("prefab_close", {}), "asks save=true|false")
            r = call("prefab_save")
            ok("prefab_save", r["saved"] == base and r["dirty"] is False, f"saved {r}")
            call("prefab_close", {})
            call("prefab_stage", {"auto_save": True})
            ok("prefab_close", call("info")["unsaved_changes"] is True and entity(vinst)["name"] == "SmokeVariantInst", "the scene's unsaved changes and ids are kept")
            ok("prefab_close", wait_for(lambda: leaf(inst, 1) is not None and close(scale(leaf(inst, 1)), [1, 2, 1]) and is_blue(leaf(inst, 1)), 10),
               "the plain instance has the base's new scale and color")
            ok("prefab_close", wait_for(lambda: leaf(vinst, 2) is not None and close(scale(leaf(vinst, 2)), [1, 2, 1]) and is_red(leaf(vinst, 2)), 10),
               "the variant instance has the new scale and keeps its red")

            # A chain: a variant of the variant.
            r = call("prefab_create_variant", {"base": vpath, "path": v2path})
            ok("prefab_variant_info", call("prefab_variant_info", {"path": v2path})["chain"] == [vpath, base], f"chain of two {r}")

            # Apply to base: in Prefab Mode of the variant, its red goes into the base.
            call("prefab_open", {"path": vpath})
            ok("prefab_apply_override", wait_for(lambda: find_one("SmokePrefabCube") is not None, 10), "variant open")
            r = call("prefab_apply_override", {"entity": "SmokePrefabCube", "component": "MaterialSpec"})
            ok("prefab_apply_override", r["applied_to"] == base, f"applied {r}")
            ok("prefab_apply_override", not any(o["component"] == "MaterialSpec" for o in call("prefab_variant_info", {"path": vpath})["overrides"]),
               "the variant's override went into the base")
            with open(files[0], encoding="utf-8") as f:
                ok("prefab_apply_override", "red: 1.0" in f.read(), "the base file has the red")
            call("prefab_close", {"all": True})
            ok("prefab_stage", call("prefab_stage")["context"] == "scene", "back in the scene")
            call("delete", {"entities": [inst, vinst]})
        finally:
            if call("prefab_stage")["context"] != "scene":
                call("prefab_close", {"all": True, "save": False})
            for f in files:
                if os.path.basename(f).startswith("SmokeModeBase") and os.path.isfile(f):
                    discard(f)
    step("prefab_open", prefab_mode_and_variants)

    def reparent():
        # Reorder a root among the roots (like dragging it in the Hierarchy), then put it back.
        roots = [n["name"] for n in call("scene_tree", {})["entities"]]
        r = call("reparent", {"entity": "SmokeCube", "parent": None, "index": 0})
        moved = [n["name"] for n in call("scene_tree", {})["entities"]]
        ok("reparent", r["index"] == 0 and moved[0] == "SmokeCube", f"root to index 0: {moved[:4]}")
        call("reparent", {"entity": "SmokeCube", "parent": None, "index": roots.index("SmokeCube")})
        ok("reparent", [n["name"] for n in call("scene_tree", {})["entities"]] == roots, "root back in place")
        before = entity("SmokeBall")["world_position"]
        r = call("reparent", {"entity": "SmokeBall", "parent": "SmokeGroup"})
        ok("reparent", r["parent"]["name"] == "SmokeGroup", "new parent")
        after = entity("SmokeGroup/SmokeBall")["world_position"]
        ok("reparent", close(before, after), f"world position kept {before} -> {after}")
        r = call("reparent", {"entity": "SmokeBall", "index": 0})
        ok("reparent", r["index"] == 0, f"reorder to index 0: {r}")
        names = [c["name"] for c in entity("SmokeGroup")["children"]]
        ok("reparent", names[0] == "SmokeBall", f"children order {names}")
        r = call("reparent", {"entity": "SmokeBall", "parent": None})
        ok("reparent", r["parent"] is None and close(entity("SmokeBall")["world_position"], before), "back to root, position kept")
        ok("reparent", "descendant" in call_err("reparent", {"entity": "SmokeGroup", "parent": "SmokeGroup/SmokeCylinder"}), "cycle error")
    step("reparent", reparent)

    # --- undo / redo ----------------------------------------------------------------
    def undo_redo():
        r = call("undo")
        ok("undo", "reparent" in r["undone"], f"undid {r}")
        ok("undo", entity("SmokeBall")["parent"]["name"] == "SmokeGroup", "SmokeBall back under the group")
        r = call("redo")
        ok("redo", "reparent" in r["redone"], f"redid {r}")
        ok("redo", entity("SmokeBall")["parent"] is None, "SmokeBall is a root again")
    step("undo", undo_redo)

    # --- batch -------------------------------------------------------------------------
    def batch():
        steps_before = call("info")["undo_steps"]
        r = call("batch", {"commands": [
            {"method": "editor.spawn", "params": {"kind": "cube", "name": "BatchA", "position": [-3, 0.5, 0]}},
            {"method": "spawn", "params": {"kind": "sphere", "name": "BatchB", "parent": "BatchA", "position": [0, 1, 0]}},
            {"method": "editor.set_material", "params": {"entity": "BatchA", "color": "yellow"}},
            {"method": "editor.reparent", "params": {"entity": "BatchB", "parent": None}},
        ]})
        ok("batch", all("ok" in x for x in r), f"all ok {r}")
        ok("batch", close(entity("BatchB")["world_position"], [-3, 1.5, 0]), "reparent inside a batch keeps the world position")
        ok("batch", call("info")["undo_steps"] == steps_before + 1, "one undo step")
        call("undo")
        ok("batch", find_one("BatchA") is None and find_one("BatchB") is None, "undo removes the whole batch")
        call("redo")
        ok("batch", find_one("BatchA") is not None, "redo restores it")
        r = call("batch", {"commands": [
            {"method": "editor.spawn", "params": {"kind": "cube", "name": "BatchC"}},
            {"method": "editor.spawn", "params": {"kind": "dragon"}},
            {"method": "editor.spawn", "params": {"kind": "cube", "name": "BatchD"}},
        ]})
        ok("batch", "ok" in r[0] and "error" in r[1] and "skipped" in r[2], f"stops at first error {r}")
        r = call("batch", {"continue_on_error": True, "commands": [
            {"method": "editor.delete", "params": {"entity": "NoSuchThing"}},
            {"method": "editor.delete", "params": {"entities": ["BatchA", "BatchC"]}},
            {"method": "world.query", "params": {}},
        ]})
        ok("batch", "error" in r[0] and r[1].get("ok", {}).get("deleted") == 2 and "error" in r[2], f"continue_on_error {r}")
    step("batch", batch)

    def delete():
        tmp = call("spawn", {"kind": "cube", "name": "SmokeTemp"})
        r = call("delete", {"entity": tmp["id"]})
        ok("delete", r["deleted"] == 1 and find_one("SmokeTemp") is None, "deleted")
        call("spawn", {"kind": "cube", "name": "SmokeTemp"})
        call("spawn", {"kind": "cube", "name": "SmokeTemp2"})
        r = call("delete", {"entities": ["SmokeTemp", "SmokeTemp2"]})
        ok("delete", r["deleted"] == 2, "deleted several")
    step("delete", delete)

    # --- selection / camera / view / screenshot ----------------------------------------
    def select():
        r = call("select", {"entities": ["SmokeCube", "SmokeLamp"]})
        ok("select", [x["name"] for x in r] == ["SmokeCube", "SmokeLamp"], "selected")
        ok("select", len(call("info")["selection"]) == 2, "info shows it")
        call("select", {"entities": []})
        ok("select", call("info")["selection"] == [], "cleared")
    step("select", select)

    def focus():
        r = call("focus", {"entity": "SmokeCube"})
        ok("focus", r["focused"] == 1, "focused")
        cam = call("camera")
        ok("focus", close(cam["pivot"], [0, 0.5, 0], 0.05), f"pivot on the cube {cam['pivot']}")
        ok("focus", "nothing to focus" in call_err("focus"), "error without selection")
    step("focus", focus)

    def camera():
        r = call("camera", {"position": [6, 4, 6], "look_at": "SmokeCube"})
        ok("camera", close(r["position"], [6, 4, 6], 1e-2) and close(r["pivot"], [0, 0.5, 0], 0.05), f"position + look_at {r}")
        r = call("camera", {"pivot": [0, 0, 0], "distance": 10, "yaw": 30, "pitch": -20})
        ok("camera", r["yaw"] == 30 and r["pitch"] == -20 and r["distance"] == 10, f"orbit params {r}")
        ok("camera", close(call("camera")["position"], r["position"]), "read back")
        ok("camera", call("info")["editor_camera"]["yaw"] == 30, "info shows the pose")
        # The 2D Scene view: centre / height, look_at centres it, the 3D pose is kept.
        r = call("camera", {"two_d": True, "center": [1, 2], "height": 50})
        ok("camera", r["two_d"] and close(r["center_2d"], [1, 2]) and r["height_2d"] == 50, f"2D view {r}")
        r = call("camera", {"look_at": [4, 5, 6]})
        ok("camera", close(r["center_2d"], [4, 5]), f"2D look_at centres {r}")
        r = call("camera", {"two_d": False})
        ok("camera", not r["two_d"] and r["yaw"] == 30, f"back to 3D, pose kept {r}")
        # The orientation gizmo's views and Iso.
        r = call("camera", {"view": "top", "ortho": True})
        ok("camera", r["pitch"] == -90 and r["ortho"] and close(r["forward"], [0, -1, 0], 1e-3), f"top view, iso {r}")
        r = call("camera", {"view": "right"})
        ok("camera", r["yaw"] == 90 and r["pitch"] == 0 and close(r["forward"], [-1, 0, 0], 1e-3), f"right view {r}")
        r = call("camera", {"view": "free"})
        ok("camera", not r["ortho"] and r["pitch"] < -20, f"free view is perspective {r}")
        ok("camera", "unknown view" in call_err("camera", {"view": "sideways"}), "bad view error")
        call("camera", {"position": [5, 4, 7], "look_at": [0, 0.5, 0]})
    step("camera", camera)

    def sprite():
        # A 2D sprite far from the rest of the scene: saved as SpriteRenderer, drawn
        # as Bevy's Sprite, picked by a click in the 2D Scene view.
        sid = call("spawn", {"kind": "sprite", "name": "SmokeSprite", "color": "red", "size": [2, 1],
                             "position": [500, 500, 0]})["id"]
        try:
            e = entity(sid)
            sr = comp(e, "SpriteRenderer")
            ok("spawn", sr is not None and sr["value"]["size"] == [2, 1] and sr["saved"], f"SpriteRenderer {sr}")
            ok("spawn", wait_for(lambda: comp(entity(sid), "Sprite") is not None), "synced to Bevy's Sprite")
            call("camera", {"two_d": True, "center": [500, 500], "height": 10})
            call("select", {"entities": []})
            x, y, w, h = call("info")["scene_view_rect"]
            call("ui_click", {"x": x + w / 2, "y": y + h / 2})
            ok("spawn", wait_for(lambda: [s["id"] for s in call("info")["selection"]] == [sid]), "a click in the 2D view picks it")
        finally:
            call("delete", {"entity": sid})
            call("camera", {"two_d": False})
    step("spawn", sprite)

    def set_view():
        call("set_view", {"view": "game"})
        ok("set_view", call("info")["view"] == "Game", "game view")
        call("set_view", {"view": "scene"})
        ok("set_view", call("info")["view"] == "Scene", "scene view")
        ok("set_view", "scene" in call_err("set_view", {"view": "top"}), "bad view error")
        r = call("set_view", {"view": "game", "aspect": "16:9"})
        ok("set_view", r["aspect"] == "16:9", f"aspect {r}")
        ok("set_view", "aspect" in call_err("set_view", {"view": "game", "aspect": "banana"}), "bad aspect error")
        ok("set_view", call("set_view", {"view": "scene", "aspect": "free"})["aspect"] == "Free Aspect", "aspect reset")
    step("set_view", set_view)

    def screenshot():
        time.sleep(0.5)  # let the camera move render
        r = call("screenshot")
        path = r["path"]
        ok("screenshot", r.get("pending") is True and path.endswith(".png"), f"{r}")
        ok("screenshot", wait_for(lambda: os.path.exists(path) and os.path.getsize(path) > 1000, 10), f"PNG written: {path}")
        if os.path.exists(path):
            with open(path, "rb") as f:
                ok("screenshot", f.read(8) == b"\x89PNG\r\n\x1a\n", "PNG header")
        print(f"  screenshot: {path}")
    step("screenshot", screenshot)

    # --- synthetic UI input (never the real mouse) -----------------------------------------
    def ui_idle():
        return wait_for(lambda: call("info")["ui_input_pending"] == 0, 10) and (time.sleep(0.3) or True)

    def ui_key():
        # Leave any text field that has keyboard focus (keys would go to it).
        call("ui_key", {"key": "Escape"})
        ok("ui_key", ui_idle() and wait_for(lambda: call("info")["ui_text_focus"] is False, 5), "Escape left the text field")
        call("spawn", {"kind": "cube", "name": "SmokeUiTemp"})
        r = call("ui_key", {"key": "Z", "modifiers": ["ctrl"]})
        ok("ui_key", r["queued_frames"] == 4, f"ctrl down, Z down, Z up, ctrl up: {r}")
        ok("ui_key", ui_idle() and wait_for(lambda: find_one("SmokeUiTemp") is None, 5), "ctrl+Z undid the spawn")
        ok("ui_key", "unknown key" in call_err("ui_key", {"key": "NoSuchKey"}), "bad key error")
    step("ui_key", ui_key)

    def search():
        r = call("search", {"query": "SmokeCube"})
        objs = [x for x in r["results"] if x["kind"] == "object"]
        ok("search", bool(objs) and objs[0]["title"] == "SmokeCube" and objs[0]["entity"]["name"] == "SmokeCube", f"finds the object first {objs[:1]}")
        r = call("search", {"query": "gold", "kinds": ["asset"]})
        ok("search", any(x["path"] == "materials/gold.material.ron" for x in r["results"]) and all(x["kind"] == "asset" for x in r["results"]), f"asset by name {r['results'][:2]}")
        r = call("search", {"query": "a: materials/"})
        ok("search", r["count"] > 0 and all(x["path"].startswith("materials/") for x in r["results"]), "path query with a prefix")
        ok("search", call("search", {"query": "zzqqxx"})["count"] == 0, "no match")
        ok("search", "required" in call_err("search", {}), "missing query error")
    step("search", search)

    def script_api():
        r = call("script_api")
        names = {(e["name"], e["kind"]) for e in r["entries"]}
        ok("script_api", ("vec3", "function") in names and ("rotate_y", "method") in names and ("position", "property") in names, f"{r['count']} entries")
        rot = call("script_api", {"filter": "rotate_y"})["entries"]
        ok("script_api", rot and rot[0]["on"] == "Entity" and rot[0]["signatures"] == ["rotate_y(degrees: f64)"], f"signature with argument names {rot}")
        ok("script_api", all(e.get("doc") for e in r["entries"]), "every entry says what it does (doc)")
    step("script_api", script_api)

    def ui_find():
        r = call("ui_find")
        ws = r["widgets"]
        ok("ui_find", r["count"] > 10 and all(len(w["rect"]) == 4 and len(w["center"]) == 2 for w in ws), f"{r['count']} widgets with rects")
        play = call("ui_find", {"text": "Play", "role": "button"})["widgets"]
        ok("ui_find", bool(play) and "Play" in play[0]["text"], f"the Play button {play[:1]}")
        ok("ui_find", any("Hierarchy" in w["text"] for w in ws), "dock tabs are listed")
        ok("ui_find", call("ui_find", {"text": "zz-not-on-screen"})["count"] == 0, "no match")
    step("ui_find", ui_find)

    def ui_click():
        call("select", {"entities": ["SmokeCube"]})
        x, y, w, h = call("info")["scene_view_rect"]
        # The sky at the top of the Scene view: nothing to pick, so the selection clears.
        r = call("ui_click", {"x": x + w * 0.5, "y": y + h * 0.04})
        ok("ui_click", r["queued_frames"] == 4, f"press, held 2 frames, release: {r}")
        ok("ui_click", ui_idle() and wait_for(lambda: call("info")["selection"] == [], 5), "click on empty sky cleared the selection")
        ok("ui_click", "required" in call_err("ui_click", {"x": 10}), "missing y error")
        # By a widget's text: the Hierarchy row selects the object.
        r = call("ui_click", {"target": "SmokeCube"})
        ok("ui_click", "SmokeCube" in r["clicked"]["text"], f"clicked {r.get('clicked')}")
        ok("ui_click", ui_idle() and wait_for(lambda: [e["name"] for e in call("info")["selection"]] == ["SmokeCube"], 5), "target click selected SmokeCube")
        ok("ui_click", "no visible widget" in call_err("ui_click", {"target": "zz-not-on-screen"}), "unknown target error")
        call("select", {"entities": []})
        ok("ui_click", "button" in call_err("ui_click", {"x": 1, "y": 1, "button": "fourth"}), "bad button error")
    step("ui_click", ui_click)

    def ui_drag_scroll_type():
        x, y, w, h = call("info")["scene_view_rect"]
        r = call("ui_drag", {"from": [x + 5, y + 5], "to": [x + 15, y + 8], "steps": 4})
        ok("ui_drag", r["queued_frames"] == 8, f"move, press, 4 moves, settle, release: {r}")
        ok("ui_drag", "[x, y]" in call_err("ui_drag", {"from": [1], "to": [2, 2]}), "bad point error")
        r = call("ui_hover", {"x": x + 5, "y": y + 5, "frames": 3, "modifiers": ["ctrl"]})
        ok("ui_hover", r["queued_frames"] == 5, f"ctrl down, 3 moves, ctrl up: {r}")
        r = call("ui_scroll", {"x": 5, "y": 5, "lines": 0})
        ok("ui_scroll", r["queued_frames"] == 2, f"{r}")
        r = call("ui_type", {"text": "ab"})
        ok("ui_type", r["queued_frames"] == 4, f"{r}")
        ok("ui_type", ui_idle(), "all input played")
    step("ui_drag", ui_drag_scroll_type)

    # --- assets / systems / resources ------------------------------------------------------
    def list_assets():
        lst = call("list_assets")
        kinds = {a["path"]: a["kind"] for a in lst}
        ok("list_assets", kinds.get("models") == "folder", "folders listed")
        ok("list_assets", any(k == "model" for k in kinds.values()), "models detected")
        ok("list_assets", any(k == "scene" for k in kinds.values()), "scenes detected")
        sub = call("list_assets", {"dir": "scenes"})
        ok("list_assets", all(a["path"].startswith("scenes/") for a in sub), "subfolder")
        ok("list_assets", "no folder" in call_err("list_assets", {"dir": "nope"}), "bad dir error")
    step("list_assets", list_assets)

    def systems():
        r = call("systems", {"include_engine": True, "schedule": "Update"})
        ok("systems", len(r["schedules"]) == 1 and r["schedules"][0]["schedule"] == "Update" and r["schedules"][0]["systems"], "Update systems")
        r = call("systems", {"include_engine": True, "filter": "rotator"})
        ok("systems", any("run_rotators" in s for sch in r["schedules"] for s in sch["systems"]), "filter finds run_rotators")
        r = call("systems")
        ok("systems", "note" in r, "game-only listing with note")
        ok("systems", "Available" in call_err("systems", {"schedule": "Nope"}), "unknown schedule error")
    step("systems", systems)

    def resources():
        r = call("resources", {"include_engine": True, "filter": "SimulationState", "values": True})
        names = [x["type_path"] for x in r["resources"]]
        ok("resources", any("State<" in n for n in names), f"state resource found {names}")
        st = [x for x in r["resources"] if x["name"].startswith("State<")]
        ok("resources", st and st[0].get("value") == "Editing", f"value {st[:1]}")
        r = call("resources")
        ok("resources", "note" in r and isinstance(r["resources"], list), "game-only listing")
    step("resources", resources)

    def player_prefs():
        r = call("player_prefs")
        ok("player_prefs", r["file"].endswith("player_prefs.ron") and isinstance(r["values"], dict), f"{r}")
        r = call("input_actions")
        ok("player_prefs", r["overrides"] == [] and r["rebinding"] is None, "no overrides while editing")
        ok("input_actions", set(r["devices"]) == {"keyboard", "mouse", "gamepads"}, f"devices {r['devices']}")
    step("player_prefs", player_prefs)

    # --- play mode ----------------------------------------------------------------------
    def play():
        call("set_component", {"entity": "SmokeCube", "component": "Mover", "value": {"velocity": [2, 0, 0]}})
        start = entity("SmokeCube")["transform"]["position"]
        steps_before = call("info")["undo_steps"]
        r = call("play")
        ok("play", r["simulation"] == "Playing", f"{r}")
        ok("play", wait_for(lambda: call("info")["simulation"] == "Playing"), "state Playing")
        call("add_component", {"entity": "SmokeBall", "component": "Oscillator"})  # added during play
        ok("play", wait_for(lambda: not close(entity("SmokeCube")["transform"]["position"], start), 3), "the Mover moves the cube")

        r = call("pause")
        ok("pause", wait_for(lambda: call("info")["simulation"] == "Paused"), "state Paused")
        p1 = entity("SmokeCube")["transform"]["position"]
        time.sleep(0.3)
        ok("pause", close(entity("SmokeCube")["transform"]["position"], p1), "nothing moves while paused")
        call("pause")
        ok("pause", wait_for(lambda: call("info")["simulation"] == "Paused", 1), "pause is idempotent")

        call("step")
        ok("step", wait_for(lambda: call("info")["simulation"] == "Paused" and not close(entity("SmokeCube")["transform"]["position"], p1), 3),
           "one frame advanced, paused again")

        r = call("stop")
        ok("stop", r["simulation"] == "Editing", f"{r}")
        ok("stop", wait_for(lambda: call("info")["simulation"] == "Editing"), "state Editing")
        ok("stop", close(entity("SmokeCube")["transform"]["position"], start), "position restored")
        ok("stop", comp(entity("SmokeBall"), "Rotator") is not None, "components from before play kept")
        ok("stop", comp(entity("SmokeBall"), "Oscillator") is None, "components added during play removed")
        info = call("info")
        ok("stop", info["undo_steps"] == steps_before, "play does not add undo steps")
        call("remove_component", {"entity": "SmokeCube", "component": "Mover"})
        call("remove_component", {"entity": "SmokeBall", "component": "Rotator"})
        ok("step", "paused" in call_err("step"), "step outside pause errors")
    step("play", play)

    # Physics across Play / Stop rounds: Stop must take the colliders out so the
    # next Play doesn't find a stale copy (a sensor reporting itself, CCD's
    # "collider AABB cannot intersect itself" assertion in debug builds).
    def physics_replay():
        rel = "scripts/_smoke_sensor.rhai"
        path = os.path.join(assets_dir, "scripts", "_smoke_sensor.rhai")
        with open(path, "w", newline="\n") as f:
            f.write("fn on_trigger(other) {\n    print(`sensor touched ${other.name}`);\n}\n")
        body = call("spawn", {"kind": "sphere", "name": "SmokeCcdBall", "position": [40, 3, 0]})["id"]
        sensor = call("spawn", {"kind": "cube", "name": "SmokeSensor", "position": [40, 1, 0]})["id"]
        try:
            call("add_component", {"entity": body, "component": "RigidBody3d", "value": {"ccd": True}})
            call("add_component", {"entity": body, "component": "Collider3d"})
            call("add_component", {"entity": sensor, "component": "Collider3d", "value": {"sensor": True}})
            call("add_component", {"entity": sensor, "component": "Script", "value": {"path": rel}})
            r = call("physics_debug", {"entity": body})
            ok("physics_debug", not r["playing"] and r["stats"]["dynamic_bodies"] == 0 and r["body"] is None, "editing: nothing simulated")
            r = call("physics_debug", {"settings": {"show_contacts": True}})
            ok("physics_debug", r["settings"]["show_contacts"] is True, "a draw setting changed")
            call("physics_debug", {"settings": {"show_contacts": False}})
            ok("physics_debug", "unknown setting" in call_err("physics_debug", {"settings": {"nope": True}}), "bad setting error")
            for round_ in range(3):
                since = call("logs", {"limit": 1})["next_seq"]
                call("play")
                ok("physics_replay", wait_for(lambda: call("info")["simulation"] == "Playing"), f"round {round_ + 1} playing")
                time.sleep(1.2)  # the ball falls through the sensor
                if round_ == 0:
                    r = call("physics_debug", {"entity": body})
                    b = r["body"] or {}
                    ok("physics_debug", r["playing"] and r["stats"]["dynamic_bodies"] >= 1 and r["stats"]["triggers"] >= 1,
                       f"stats while playing {r['stats']}")
                    ok("physics_debug", b.get("kind") == "Dynamic" and b.get("mass", 0) > 0, f"the ball's body {b}")
                    s = call("physics_debug", {"entity": sensor})["body"] or {}
                    ok("physics_debug", s.get("kind") == "Static", f"a collider alone is static {s}")
                touched = [e["message"] for e in call("logs", {"since": since, "filter": "sensor touched"})["entries"]]
                ok("physics_replay", any("SmokeCcdBall" in m for m in touched) and not any("SmokeSensor" in m for m in touched),
                   f"round {round_ + 1}: the sensor sees the ball, never itself: {touched}")
                call("stop")
                ok("physics_replay", wait_for(lambda: call("info")["simulation"] == "Editing"), f"round {round_ + 1} stopped")
        finally:
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            for e in (body, sensor):
                try:
                    call("delete", {"entity": e})
                except Exception:
                    pass
            discard(path)
    step("physics_replay", physics_replay)

    # Shape casts (Unity's SphereCast / BoxCast and *All), the Physics Debugger's
    # Queries (its own cast, the Scene view tool, script queries) and, while
    # playing, Rigidbody Info and forces with a ForceMode.
    def physics_queries():
        rel = "scripts/_smoke_query.rhai"
        path = os.path.join(assets_dir, "scripts", "_smoke_query.rhai")
        with open(path, "w", newline="\n") as f:
            f.write("fn update(dt) {\n    raycast(this.position, vec3(0, -1, 0), 20.0);\n}\n")
        floor = call("spawn", {"kind": "cube", "name": "SmokeQFloor", "position": [60, -0.5, 0], "scale": [10, 1, 10]})["id"]
        trigger = call("spawn", {"kind": "sphere", "name": "SmokeQTrigger", "position": [60, 2, 0]})["id"]
        ball = call("spawn", {"kind": "sphere", "name": "SmokeQBall", "position": [63, 0.5, 3]})["id"]
        try:
            call("add_component", {"entity": floor, "component": "Collider3d"})
            call("add_component", {"entity": trigger, "component": "Collider3d", "value": {"sensor": True}})
            call("add_component", {"entity": trigger, "component": "Script", "value": {"path": rel}})
            call("add_component", {"entity": ball, "component": "RigidBody3d", "value": {"mass": 2.0}})
            call("add_component", {"entity": ball, "component": "Collider3d"})
            down = {"direction": [0, -1, 0], "max_distance": 50}
            # A small ball dropped from y = 10: triggers are passed through by default.
            r = call("shape_cast", {"shape": "sphere", "center": [60, 10, 0], "radius": 0.25, "all": True, **down})
            first = (r["hits"] or [{}])[0]
            ok("shape_cast", r["hit"] and first.get("entity", {}).get("name") == "SmokeQFloor" and abs(first["distance"] - 9.75) < 0.01,
               f"lands on the floor {r}")
            r = call("shape_cast", {"shape": "sphere", "center": [60, 10, 0], "radius": 0.25, "all": True, "triggers": "collide", **down})
            names = [h["entity"]["name"] for h in r["hits"]]
            ok("shape_cast", names[:2] == ["SmokeQTrigger", "SmokeQFloor"] and abs(r["hits"][0]["distance"] - 7.25) < 0.01,
               f"with triggers: the trigger first, then the floor {names}")
            # A bar 2 long: lying it falls 4.9, stood up (roll 90) only 4.
            bar = {"shape": "box", "center": [57, 5, 3], "half_extents": [1, 0.1, 0.1], **down}
            lying = call("shape_cast", bar)["nearest"] or {}
            standing = call("shape_cast", {**bar, "rotation": [0, 0, 90]})["nearest"] or {}
            ok("shape_cast", abs(lying.get("distance", -1) - 4.9) < 0.01 and abs(standing.get("distance", -1) - 4.0) < 0.01,
               f"a rotated box {lying.get('distance')} / {standing.get('distance')}")
            ok("shape_cast", "sphere, box or capsule" in call_err("shape_cast", {"center": [0, 0, 0]}), "missing shape error")
            # The Physics Debugger's own cast (drawn in the Scene view until cleared).
            r = call("physics_debug_query", {"shape": "ray", "origin": [57, 10, -3], "all": True, **down})
            res = r["result"] or {}
            ok("physics_debug_query", r["cast"] and res.get("kind") == "ray" and res.get("hit")
               and res["hits"][0]["entity"]["name"] == "SmokeQFloor" and abs(res["hits"][0]["distance"] - 10) < 0.01, f"a ray {res}")
            r = call("physics_debug_query", {"shape": "capsule", "radius": 0.3, "height": 1.0, "origin": [57, 10, -3]})
            ok("physics_debug_query", r["result"]["kind"] == "capsule_cast" and abs(r["hits"][0]["distance"] - 9.2) < 0.01,
               f"a capsule (bottom 0.8 below its center) {r['hits'][:1]}")
            ok("physics_debug_query", call("physics_debug_query", {"clear": True})["result"] is None, "clear")
            ok("physics_debug_query", "unknown shape" in call_err("physics_debug_query", {"shape": "cone"}), "bad shape error")
            # The Scene view tool with synthetic input: a click casts from the camera through the cursor.
            ok("physics_debug_query", call("physics_debug_query", {"tool": True, "shape": "ray"})["tool"], "the Scene view tool is on")
            ok("physics_debug_query", wait_for(lambda: call("info")["scene_view_rect"] is not None, 5), "the Scene view is drawn")
            x, y, w, h = call("info")["scene_view_rect"]
            call("ui_click", {"x": x + w * 0.5, "y": y + h * 0.5})
            ok("physics_debug_query", ui_idle() and wait_for(lambda: (call("physics_debug_query", {})["result"] or {}).get("source") == "debugger", 5),
               "a Scene view click cast a ray")
            ok("physics_debug_query", call("physics_debug_query", {"tool": False, "clear": True})["tool"] is False, "tool off")
            # Edit mode has no simulated bodies.
            ok("body_info", "no simulated body" in call_err("body_info", {"entity": ball}), "editing: no body")
            call("play")
            ok("physics_queries", wait_for(lambda: call("info")["simulation"] == "Playing"), "playing")
            def simulated():
                try:
                    return call("body_info", {"entity": ball})["kind"] == "Dynamic"
                except RpcError:
                    return False
            ok("body_info", wait_for(simulated, 5), "the ball is simulated")
            b = call("body_info", {"entity": ball})
            ok("body_info", b["kind"] == "Dynamic" and abs(b["mass"] - 2.0) < 1e-3 and min(b["inertia_tensor"]) > 0
               and len(b["world_center_of_mass"]) == 3, f"Info {b}")
            # VelocityChange ignores mass; an Impulse of 4 on 2 kg adds 2 m/s (both at once).
            r = call("physics_apply", {"entity": ball, "mode": "velocity_change", "force": [0, 0, 5]})
            vz = r["body"]["linear_velocity"][2]
            ok("physics_apply", r["applied"] == 1 and abs(vz - 5.0) < 0.3, f"velocity change {vz}")
            r = call("physics_apply", {"entity": ball, "mode": "impulse", "force": [0, 0, 4]})
            ok("physics_apply", abs(r["body"]["linear_velocity"][2] - vz - 2.0) < 0.3, f"impulse on 2 kg {r['body']['linear_velocity']}")
            r = call("physics_apply", {"entity": ball, "mode": "impulse", "explosion": {"force": 10, "center": [63, -2, 3], "radius": 0}})
            ok("physics_apply", r["body"]["linear_velocity"][1] > 1.0, f"an explosion below lifts it {r['body']['linear_velocity']}")
            # An acceleration held for 0.3 s (the Inspector's Duration): ~6 m/s more along z, then it comes off.
            vz0 = call("body_info", {"entity": ball})["linear_velocity"][2]
            r = call("physics_apply", {"entity": ball, "mode": "acceleration", "force": [0, 0, 20], "duration": 0.3})
            ok("physics_apply", r["applied"] == 1 and "duration" in r["note"], f"held {r['note']}")
            time.sleep(0.8)
            vz1 = call("body_info", {"entity": ball})["linear_velocity"][2]
            ok("physics_apply", vz1 - vz0 > 3.0, f"a held acceleration sped it up {vz0} -> {vz1}")
            time.sleep(0.4)
            vz2 = call("body_info", {"entity": ball})["linear_velocity"][2]
            ok("physics_apply", vz2 - vz1 < 1.0, f"and came off when its time was up {vz1} -> {vz2}")
            ok("physics_apply", "Static" in call_err("physics_apply", {"entity": floor, "force": [0, 1, 0]}), "a static body takes no forces")
            ok("physics_apply", "unknown force mode" in call_err("physics_apply", {"entity": ball, "mode": "shove", "force": [0, 1, 0]}),
               "bad mode error")
            # Show script queries: the trigger's script raycasts every frame.
            call("physics_debug_query", {"record_script_queries": True, "frames": 10})
            ok("physics_debug_query", wait_for(lambda: any(q["source"] == "script" and q["kind"] == "ray"
                                                          for q in call("physics_debug_query", {})["recording"]["recent"]), 5),
               "a script's raycast is recorded")
            r = call("physics_debug_query", {"record_script_queries": False})
            ok("physics_debug_query", not r["recording"]["on"] and r["recording"]["shown"] == 0, "recording off forgets")
        finally:
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            call("physics_debug_query", {"record_script_queries": False, "tool": False, "clear": True})
            for e in (floor, trigger, ball):
                try:
                    call("delete", {"entity": e})
                except Exception:
                    pass
            discard(path)
    step("physics_queries", physics_queries)

    # Presets (Unity's): save a component's values as a file, apply them elsewhere.
    def presets():
        rel = "presets/_smoke_shiny.preset.ron"
        path = os.path.join(assets_dir, "presets", "_smoke_shiny.preset.ron")
        a = call("spawn", {"kind": "cube", "name": "SmokePresetA", "position": [60, 1, 0]})["id"]
        b = call("spawn", {"kind": "cube", "name": "SmokePresetB", "position": [62, 1, 0]})["id"]
        c = call("spawn", {"kind": "empty", "name": "SmokePresetC"})["id"]
        try:
            call("set_component", {"entity": a, "component": "MaterialSpec", "value": {"metallic": 0.9, "roughness": 0.15, "base_color": "#ff2020"}})
            r = call("save_preset", {"entity": a, "component": "MaterialSpec", "path": rel})
            ok("save_preset", r["path"] == rel and os.path.isfile(path), f"{r}")
            with open(path, encoding="utf-8") as f:
                ok("save_preset", "MaterialSpec" in f.read(), "the file names its component")
            r = call("apply_preset", {"entities": [b, c], "path": rel})
            ok("apply_preset", r["applied"] == 1, f"applied to the one with a MaterialSpec: {r}")
            va, vb = comp(entity("SmokePresetA"), "MaterialSpec")["value"], comp(entity("SmokePresetB"), "MaterialSpec")["value"]
            ok("apply_preset", va == vb, "B looks like A")
            ok("apply_preset", "has no" in call_err("apply_preset", {"entity": c, "path": rel}), "an object without the component")
            call("undo")
            ok("apply_preset", comp(entity("SmokePresetB"), "MaterialSpec")["value"] != va, "one undo step")
        finally:
            for e in (a, b, c):
                try:
                    call("delete", {"entity": e})
                except Exception:
                    pass
            if os.path.isfile(path):
                discard(path)
    step("presets", presets)

    # Joints: a 10 kg weight on a 1 N fixed joint to the world breaks it at
    # once, and the object's script hears about it.
    def joints():
        rel = "scripts/_smoke_joint.rhai"
        path = os.path.join(assets_dir, "scripts", "_smoke_joint.rhai")
        with open(path, "w", newline="\n") as f:
            f.write("fn on_joint_break(force) {\n    print(`joint broke ${force}`);\n}\n")
        hinge = call("spawn", {"kind": "cube", "name": "SmokeHinge", "position": [46, 3, 0]})["id"]
        weight = call("spawn", {"kind": "cube", "name": "SmokeWeight", "position": [50, 3, 0]})["id"]
        try:
            for e in (hinge, weight):
                call("add_component", {"entity": e, "component": "Collider3d"})
            call("add_component", {"entity": hinge, "component": "RigidBody3d", "value": {"initial_velocity": [0, 0, 3], "gravity_scale": 0.0}})
            call("add_component", {"entity": hinge, "component": "Joint3d", "value": {"kind": "Hinge", "anchor": [-0.5, 0, 0], "axis": [0, 1, 0]}})
            call("add_component", {"entity": weight, "component": "RigidBody3d", "value": {"mass": 10.0}})
            call("add_component", {"entity": weight, "component": "Joint3d", "value": {"kind": "Fixed", "break_force": 1.0}})
            call("add_component", {"entity": weight, "component": "Script", "value": {"path": rel}})
            since = call("logs", {"limit": 1})["next_seq"]
            call("play")
            ok("joints", wait_for(lambda: call("info")["simulation"] == "Playing"), "playing")
            ok("joints", wait_for(lambda: any("joint broke" in e["message"] for e in call("logs", {"since": since})["entries"]), 5),
               "a weight breaks its weak joint (on_joint_break)")
            # The break comes within a few frames of Play: give the hinge time to swing.
            wait_for(lambda: abs(entity("SmokeHinge")["transform"]["rotation"][1]) > 5, 3)
            t = entity("SmokeHinge")["transform"]
            yaw = math.radians(t["rotation"][1])
            edge = [t["position"][0] - 0.5 * math.cos(yaw), t["position"][2] + 0.5 * math.sin(yaw)]
            ok("joints", abs(t["rotation"][1]) > 5 and abs(edge[0] - 45.5) < 0.05 and abs(edge[1]) < 0.05,
               f"the hinge turns ({t['rotation'][1]:.1f} deg) around its edge {edge}")
            call("stop")
            ok("joints", wait_for(lambda: call("info")["simulation"] == "Editing"), "stopped")
            ok("joints", close(entity("SmokeHinge")["transform"]["position"], [46, 3, 0]), "Stop puts the hinge back")
        finally:
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            for e in (hinge, weight):
                try:
                    call("delete", {"entity": e})
                except Exception:
                    pass
            discard(path)
    step("joints", joints)

    def scene_switch():
        target_rel = "scenes/_smoke/switch_target.scn.ron"
        target = os.path.join(assets_dir, "scenes", "_smoke", "switch_target.scn.ron")
        rel = "scripts/_smoke_switch.rhai"
        path = os.path.join(assets_dir, "scripts", "_smoke_switch.rhai")
        # (On a project the test has not run on before, the scratch folder is not there yet.)
        os.makedirs(os.path.dirname(target), exist_ok=True)
        with open(target, "w", newline="\n") as f:
            f.write('(\n  resources: {},\n  entities: {\n    1: (\n      components: {\n'
                    '        "bevy_ecs::name::Name": "SwitchedIn",\n'
                    '        "bevy_transform::components::transform::Transform": (translation: (0.0, 1.0, 0.0), rotation: (0.0, 0.0, 0.0, 1.0), scale: (1.0, 1.0, 1.0)),\n'
                    '      },\n    ),\n  },\n)\n')
        # reload_scene: the cube rises and restarts its scene 1 unit up, so it never gets higher.
        with open(path, "w", newline="\n") as f:
            f.write("fn update(dt) {\n    if !this.has(\"y0\") { this.y0 = this.position.y; }\n"
                    "    this.position = this.position + vec3(0.0, dt * 4.0, 0.0);\n"
                    "    if this.position.y > this.y0 + 1.0 { reload_scene(); }\n}\n")
        start = entity("SmokeCube")["transform"]["position"]
        try:
            call("add_component", {"entity": "SmokeCube", "component": "Script", "value": {"path": rel}})
            call("play")
            ok("scene_switch", wait_for(lambda: call("info")["simulation"] == "Playing"), "playing")
            info = call("info")
            ok("scene_switch", info["running_scene"] == (info["scene_asset_path"] or ""), f"running_scene is the open scene {info['running_scene']!r}")
            ids, ys = set(), []
            t_end = time.time() + 2.0
            while time.time() < t_end:
                e = entity("SmokeCube")
                ids.add(e["id"])
                ys.append(e["transform"]["position"][1])
                time.sleep(0.05)
            ok("scene_switch", len(ids) >= 3 and max(ys) < start[1] + 1.3 and max(ys) > start[1] + 0.3,
               f"reload_scene restarts the scene: {len(ids)} cube ids, y {min(ys):.2f}..{max(ys):.2f} from {start[1]:.2f}")
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            # load_scene: another file replaces the scene; Stop brings the edited scene back.
            with open(path, "w", newline="\n") as f:
                f.write("fn update(dt) {\n    if play_time() > 0.2 { load_scene(\"" + target_rel + "\"); }\n}\n")
            time.sleep(0.5)  # the asset watcher picks up the new script text
            call("play")
            ok("scene_switch", wait_for(lambda: find_one("SwitchedIn") is not None and find_one("SmokeCube") is None, 5),
               "load_scene replaced the scene")
            ok("scene_switch", call("info")["running_scene"] == target_rel, f"running_scene {call('info')['running_scene']}")
            call("stop")
            ok("scene_switch", wait_for(lambda: call("info")["simulation"] == "Editing"), "stopped")
            ok("scene_switch", find_one("SwitchedIn") is None and find_one("SmokeCube") is not None, "Stop returns to the edited scene")
            ok("scene_switch", close(entity("SmokeCube")["transform"]["position"], start), "with its values")
            ok("scene_switch", call("info")["running_scene"] is None, "running_scene only while playing")
        finally:
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            try:
                call("remove_component", {"entity": "SmokeCube", "component": "Script"})
            except Exception:
                pass
            discard(path)
            discard(target)
    step("scene_switch", scene_switch)

    def nested_instances():
        # A prefab that contains a glTF model: Stop respawns instances; a nested
        # one used to crash Bevy's scene spawner (parent despawned in the same pass).
        r = call("spawn", {"kind": "model", "path": "models/tree.glb", "name": "SmokeModelPrefab", "position": [6, 0, 6]})
        prefab_file = os.path.join(assets_dir, "prefabs", "SmokeModelPrefab.scn.ron")
        try:
            p = call("create_prefab", {"entity": r["id"]})
            ok("nested_instances", p["path"].endswith("SmokeModelPrefab.scn.ron"), f"prefab with a model inside {p}")
            ok("nested_instances", wait_for(lambda: len(call("find", {"name": "SmokeModelPrefab"})) >= 2, 5), "the model spawned inside the instance")
            call("play")
            wait_for(lambda: call("info")["simulation"] == "Playing")
            time.sleep(0.5)
            call("stop")
            ok("nested_instances", wait_for(lambda: call("info")["simulation"] == "Editing", 5), "Stop with a model inside a prefab: the editor keeps running")
            time.sleep(0.5)
            ok("nested_instances", len(call("find", {"name": "SmokeModelPrefab"})) >= 2, "the instance and its model are back")
        finally:
            try:
                call("delete", {"entity": p["instance"]["id"]})
            except Exception:
                pass
            if os.path.exists(prefab_file):
                discard(prefab_file)
    step("nested_instances", nested_instances)

    def held_keys():
        # ui_key hold_frames keeps a key down: a script sees key_pressed for that many frames.
        rel = "scripts/_smoke_keys.rhai"
        path = os.path.join(assets_dir, "scripts", "_smoke_keys.rhai")
        with open(path, "w", newline="\n") as f:
            f.write("fn update(dt) {\n    if key_pressed(\"W\") { this.position = this.position + vec3(0.0, 0.01, 0.0); }\n}\n")
        start = entity("SmokeCube")["transform"]["position"]
        try:
            call("add_component", {"entity": "SmokeCube", "component": "Script", "value": {"path": rel}})
            call("play")
            wait_for(lambda: call("info")["simulation"] == "Playing")
            time.sleep(0.5)
            call("ui_key", {"key": "W", "hold_frames": 30})
            ok("ui_key", wait_for(lambda: call("info")["ui_input_pending"] == 0, 10), "the held key was fed")
            time.sleep(0.3)
            dy = entity("SmokeCube")["transform"]["position"][1] - start[1]
            ok("ui_key", 0.25 <= dy <= 0.4, f"the script saw W held for about 30 frames (moved {dy:.2f}, expected ~0.31)")
        finally:
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            try:
                call("remove_component", {"entity": "SmokeCube", "component": "Script"})
            except Exception:
                pass
            discard(path)
    step("held_keys", held_keys)

    def import_project():
        # Attached mode only (it imports the running game's world); standalone says so.
        msg = call_err("import_project", {"dir": os.path.join(project_dir, "build", "_import_test")})
        ok("import_project", "attached" in msg, f"standalone explains it needs a running game: {msg[:80]}")
    step("import_project", import_project)

    def game_code():
        # The project's Rust code (docs/RUST_SCRIPTING.md): this test runs on a project with or without it.
        code = call("game_code")
        info_code = call("info")["game_code"]
        if code is None:
            ok("game_code", info_code is None, "null without Rust code, as editor.info says")
            msg = call_err("recompile")
            ok("recompile", "no Rust code" in msg, f"explains why: {msg[:80]}")
            scripts = call("scripts")
            ok("scripts", scripts["has_code"] is False and scripts["files"] == [], "no script files without a package")
        else:
            states = ("up_to_date", "checking", "changed", "compiling", "compiled", "failed")
            ok("game_code", code["state"] in states and code["kind"] in ("project", "engine_workspace"),
               f"state {code['state']}, kind {code['kind']}, loaded {code['loaded']}")
            ok("game_code", info_code is not None and info_code["kind"] == code["kind"], "editor.info carries it too")
            if code["kind"] == "project":
                scripts = call("scripts")
                ok("scripts", scripts["has_code"] is True and any(f["rel"] == "src/lib.rs" for f in scripts["files"]),
                   f"lists the package's files ({len(scripts['files'])})")
                # Nothing changed: cargo finds nothing to do and the editor stays as it is.
                deadline = time.time() + 60
                while call("game_code")["state"] in ("checking", "compiling") and time.time() < deadline:
                    time.sleep(0.2)
                started = call("recompile")
                ok("recompile", started["started"] is True, "starts a build")
                deadline = time.time() + 90
                state = "compiling"
                while time.time() < deadline:
                    try:
                        state = call("game_code")["state"]
                    except (urllib.error.URLError, ConnectionError, OSError):
                        state = "(restarting)"
                    if state in ("up_to_date", "failed"):
                        break
                    time.sleep(0.2)
                ok("recompile", state == "up_to_date", f"with nothing changed it ends up to date (got {state})")
            else:
                scripts = call("scripts")
                ok("scripts", isinstance(scripts["files"], list), "answers for a game of the engine's workspace")
                msg = call_err("recompile") if code["state"] == "compiling" else None
                ok("recompile", True, "not started here: it would rebuild the engine workspace's game" if msg is None else msg[:80])
        # A name no Rust module can have is refused before anything is written.
        msg = call_err("create_script", {"name": "fn"})
        ok("create_script", "not a name" in msg or "engine's workspace" in msg, f"refuses a keyword as a name: {msg[:80]}")
        prefs = call("preferences")
        ok("preferences", isinstance(prefs["external_editor"], str) and isinstance(prefs["auto_recompile"], bool),
           f"external editor {prefs['external_editor']}, auto recompile {prefs['auto_recompile']} (read only: nothing is changed)")
    step("game_code", game_code)

    def projects():
        r = call("projects")
        ok("projects", isinstance(r["projects"], list) and r["games_dir"].replace("\\", "/").rstrip("/").endswith("/games"),
           f"lists the known projects and the games folder: {str(r)[:120]}")
        ok("projects", sum(1 for p in r["projects"] if p["open"]) <= 1, "at most one of them is the open project")
        # Opening another project restarts the editor: only the refusals are checked here.
        msg = call_err("open_project", {"path": os.path.join(project_dir, "no_such_project")})
        ok("open_project", "project.ron" in msg, f"refuses a folder without project.ron: {msg[:80]}")
        msg = call_err("open_project", {"path": project_dir})
        ok("open_project", "is open" in msg, f"refuses the project that is open: {msg[:80]}")
        msg = call_err("new_game", {"name": "no/slashes"})
        ok("new_game", "letters" in msg, f"refuses a name that is no crate name: {msg[:80]}")
    step("projects", projects)

    def script_debug():
        rel = "scripts/_smoke_debug.rhai"
        path = os.path.join(assets_dir, "scripts", "_smoke_debug.rhai")
        with open(path, "w", newline="\n") as f:
            f.write("fn helper(x) {\n    let y = x * 2;\n    y\n}\n\nfn update(dt) {\n    let a = 1;\n    let b = helper(a);\n    this.seen = b;\n}\n")
        try:
            call("add_component", {"entity": "SmokeCube", "component": "Script", "value": {"path": rel}})
            r = call("script_breakpoints", {"path": rel, "line": 7})
            ok("script_breakpoints", r["breakpoints"] == [{"path": rel, "line": 7}] and not r["stopped"], f"set {r['breakpoints']}")
            ok("script_breakpoints", "no script" in call_err("script_breakpoints", {"path": "scripts/nope.rhai", "line": 1}), "missing script error")
            call("play")
            ok("script_debug", wait_for(lambda: call("script_debug")["stopped"], 5), "the breakpoint stops the script")
            d = call("script_debug")
            ok("script_debug", d["line"] == 7 and d["call"] == "update" and d["entity"]["name"] == "SmokeCube", f"stopped at line 7 in update {d.get('line')} {d.get('call')}")
            ok("script_debug", wait_for(lambda: call("info")["simulation"] == "Paused", 2), "the game is paused")
            d = call("script_debug", {"action": "over"})
            ok("script_debug", d["line"] == 8 and d["locals"].get("a") == "1", f"over -> line 8 with a = 1 {d['line']} {d['locals']}")
            d = call("script_debug", {"action": "into"})
            ok("script_debug", d["line"] == 2 and d["function"] == "helper" and len(d["stack"]) >= 2, f"into helper {d['line']} {d['function']} {d['stack']}")
            d = call("script_debug", {"action": "out"})
            ok("script_debug", d["line"] == 9 and d["locals"].get("b") == "2", f"out -> line 9 with b = 2 {d['line']} {d['locals']}")
            at = d["step"]
            d = call("script_debug", {"action": "back"})
            ok("script_debug", d["step"] == at - 1, f"back one step {at} -> {d['step']}")
            call("script_debug", {"action": "continue"})
            ok("script_debug", wait_for(lambda: call("script_debug")["stopped"], 5), "continue stops again on the next frame")
            call("script_breakpoints", {"path": rel, "clear": True})
            call("script_debug", {"action": "continue"})
            ok("script_debug", wait_for(lambda: call("info")["simulation"] == "Playing", 3) and not call("script_debug")["stopped"], "no breakpoints: plays on")
            ok("script_debug", "not stopped" in call_err("script_debug", {"action": "over"}), "stepping needs a breakpoint stop")
            # A logpoint logs (with {expr} filled in) and doesn't stop.
            since = call("logs", {"limit": 1})["next_seq"]
            r = call("script_breakpoints", {"path": rel, "line": 9, "log": "seen {b} a={a}"})
            ok("script_breakpoints", r["breakpoints"] == [{"path": rel, "line": 9, "condition": None, "log": "seen {b} a={a}"}], f"logpoint listed {r['breakpoints']}")
            logged = lambda text: any(text in e["message"] for e in call("logs", {"since": since, "filter": text})["entries"])
            ok("script_debug", wait_for(lambda: logged("seen 2 a=1"), 3), "the logpoint logs its message")
            ok("script_debug", not call("script_debug")["stopped"] and call("info")["simulation"] == "Playing", "a logpoint doesn't stop")
            # A condition: false plays on, a broken one is reported, true stops.
            call("script_breakpoints", {"path": rel, "line": 9, "set": False})
            call("script_breakpoints", {"path": rel, "line": 7, "condition": "this.seen == 99"})
            time.sleep(0.8)
            ok("script_debug", not call("script_debug")["stopped"], "a false condition doesn't stop")
            since = call("logs", {"limit": 1})["next_seq"]
            call("script_breakpoints", {"path": rel, "line": 7, "condition": "this.seen =="})
            ok("script_debug", wait_for(lambda: logged("breakpoint condition"), 3) and not call("script_debug")["stopped"], "a broken condition is reported and doesn't stop")
            call("script_breakpoints", {"path": rel, "line": 7, "condition": "this.seen == 2 && dt > 0.0"})
            ok("script_debug", wait_for(lambda: call("script_debug")["stopped"], 5), "a true condition stops")
            d = call("script_debug")
            ok("script_debug", d["line"] == 7 and d["breakpoints"][0].get("condition") == "this.seen == 2 && dt > 0.0", f"stopped on the conditional line {d.get('line')} {d['breakpoints']}")
            call("script_breakpoints", {"path": rel, "clear": True})
            call("script_debug", {"action": "continue"})
        finally:
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            call("script_breakpoints", {"path": rel, "clear": True})
            try:
                call("remove_component", {"entity": "SmokeCube", "component": "Script"})
            except Exception:
                pass
            discard(path)
            # The source index polls the folders: let it drop the file before code_navigation.
            wait_for(lambda: not any(h["file"].endswith("_smoke_debug.rhai") for h in call("find_symbol", {"query": "helper", "limit": 50})), 10)
    step("script_debug", script_debug)

    def code_errors():
        # Shaders compile when drawn: the Scene view must be showing (script_debug opened the Code tab).
        call("show_tab", {"tab": "scene"})
        errs = lambda: call("code_errors")["errors"]
        err_of = lambda rel: next((e for e in errs() if e["path"] == rel), None)
        # A shader: Bevy compiles it when something using it is drawn, so the cube goes where the camera looks.
        rel = "shaders/_smoke_err.wgsl"
        path = os.path.join(assets_dir, "shaders", "_smoke_err.wgsl")
        good = open(os.path.join(assets_dir, "shaders", "rainbow.wgsl"), encoding="utf-8").read()
        with open(path, "w", newline="\n", encoding="utf-8") as f:
            f.write(good)
        pivot = call("info")["editor_camera"]["pivot"]
        cube = call("spawn", {"kind": "cube", "name": "SmokeShaderCube", "position": pivot})["id"]
        try:
            call("add_component", {"entity": cube, "component": "ShaderMaterial", "value": {"shader": rel}})
            time.sleep(1.0)
            ok("code_errors", err_of(rel) is None, "a good shader has no error")
            # Drop the first `;` of the fragment function: the error is on the next statement.
            cut = good.index(";", good.index("@fragment"))
            want = good[:cut].count("\n") + 2
            time.sleep(1.1)  # a new modification time
            with open(path, "w", newline="\n", encoding="utf-8") as f:
                f.write(good[:cut] + good[cut + 1:])
            ok("code_errors", wait_for(lambda: err_of(rel) is not None, 8), "a broken shader is listed")
            e = err_of(rel) or {}
            ok("code_errors", e.get("kind") == "shader" and e.get("line") == want and "expected" in e.get("message", ""), f"shader line {e.get('line')} (want {want}): {e.get('message')}")
            time.sleep(1.1)
            with open(path, "w", newline="\n", encoding="utf-8") as f:
                f.write(good)
            ok("code_errors", wait_for(lambda: err_of(rel) is None, 5), "saving the fixed shader clears it")
        finally:
            call("delete", {"entity": cube})
            discard(path)
        # A shader with a vertex stage (the prelude's displaced_world) compiles on a plane.
        plane = call("spawn", {"kind": "plane", "name": "SmokeWaves", "position": pivot})["id"]
        try:
            call("add_component", {"entity": plane, "component": "ShaderMaterial", "value": {"shader": "shaders/waves.wgsl"}})
            time.sleep(2.0)
            ok("code_errors", err_of("shaders/waves.wgsl") is None, "a vertex-stage shader compiles")
        finally:
            call("delete", {"entity": plane})
        # Full-screen effects on the game camera (drawn while the Game view shows it): the samples
        # compile, and a broken one is listed on its line like an object shader.
        cam = call("find", {"component": "GameCamera"})[0]["id"]
        rel = "shaders/post/_smoke_err.wgsl"
        path = os.path.join(assets_dir, "shaders", "post", "_smoke_err.wgsl")
        call("set_view", {"view": "game"})
        try:
            call("add_component", {"entity": cam, "component": "PostProcessShader", "value": {"shader": "shaders/post/vignette.wgsl"}})
            for s in ("vignette", "pixelate", "crt"):
                call("set_component", {"entity": cam, "component": "PostProcessShader", "value": {"shader": f"shaders/post/{s}.wgsl"}})
                time.sleep(1.5)
                ok("code_errors", err_of(f"shaders/post/{s}.wgsl") is None, f"the {s} effect compiles")
            good = open(os.path.join(assets_dir, "shaders", "post", "pixelate.wgsl"), encoding="utf-8").read()
            cut = good.index(";", good.index("@fragment"))
            with open(path, "w", newline="\n", encoding="utf-8") as f:
                f.write(good[:cut] + good[cut + 1:])
            call("set_component", {"entity": cam, "component": "PostProcessShader", "value": {"shader": rel}})
            ok("code_errors", wait_for(lambda: err_of(rel) is not None, 8), "a broken effect is listed")
            e = err_of(rel) or {}
            ok("code_errors", e.get("kind") == "shader" and e.get("line") == good[:cut].count("\n") + 2, f"effect error line {e.get('line')}: {e.get('message')}")
        finally:
            call("remove_component", {"entity": cam, "component": "PostProcessShader"})
            call("set_view", {"view": "scene"})
            if os.path.exists(path):
                discard(path)
        # A script with a runtime error on line 3.
        rel = "scripts/_smoke_err.rhai"
        path = os.path.join(assets_dir, "scripts", "_smoke_err.rhai")
        with open(path, "w", newline="\n", encoding="utf-8") as f:
            f.write("fn update(dt) {\n    let a = 1;\n    let b = a + not_defined;\n}\n")
        obj = call("spawn", {"kind": "empty", "name": "SmokeErrScript"})["id"]
        try:
            call("add_component", {"entity": obj, "component": "Script", "value": {"path": rel}})
            call("play")
            ok("code_errors", wait_for(lambda: err_of(rel) is not None, 5), "a script error while playing is listed")
            e = err_of(rel) or {}
            ok("code_errors", e.get("kind") == "script" and e.get("line") == 3 and "not_defined" in e.get("message", ""), f"script line {e.get('line')}: {e.get('message')}")
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            ok("code_errors", err_of(rel) is not None, "it stays after Stop (to fix it)")
            time.sleep(1.1)
            with open(path, "w", newline="\n", encoding="utf-8") as f:
                f.write("fn update(dt) {\n    let a = 1;\n}\n")
            ok("code_errors", wait_for(lambda: err_of(rel) is None, 5), "saving the script clears it")
        finally:
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            call("delete", {"entity": obj})
            discard(path)
        # Lint warnings, without playing: code outside a fn, a \n in a backtick string.
        rel = "scripts/_smoke_lint.rhai"
        path = os.path.join(assets_dir, "scripts", "_smoke_lint.rhai")
        with open(path, "w", newline="\n", encoding="utf-8") as f:
            f.write("const SPEED = 5.0;\nfn update(dt) {\n    print(`a\\nb`);\n}\n")
        try:
            r = call("code_errors")
            mine = [(w["line"], w["column"]) for w in r.get("warnings", []) if w["path"] == rel]
            ok("code_errors", mine == [(1, 1), (3, 13)], f"lint warnings listed: {mine}")
            ok("code_errors", all(e["path"] != rel for e in r["errors"]), "a warning is not an error")
            src = call("read_source", {"path": rel, "line": 3})
            ok("read_source", src["total_lines"] == 4, "reads an assets-relative file the index has not seen yet")
        finally:
            discard(path)
    step("code_errors", code_errors)

    def game_quit():
        # A game that quits while playing stops Play; the editor stays open.
        rel = "scripts/_smoke_quit.rhai"
        path = os.path.join(assets_dir, "scripts", "_smoke_quit.rhai")
        with open(path, "w", newline="\n", encoding="utf-8") as f:
            f.write('fn update(dt) {\n    if key_just_pressed("Q") { quit(); }\n}\n')
        obj = call("spawn", {"kind": "empty", "name": "SmokeQuit"})["id"]
        try:
            call("add_component", {"entity": obj, "component": "Script", "value": {"path": rel}})
            call("play")
            ok("play", wait_for(lambda: call("info")["game_focus"], 3), "Play gives the game the input (game_focus)")
            call("ui_key", {"key": "Q"})
            ok("play", wait_for(lambda: call("info")["simulation"] == "Editing", 5), "quit() in a script stops Play")
            ok("play", call("info")["simulation"] == "Editing", "the editor is still running")
        finally:
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            call("delete", {"entity": obj})
            discard(path)
    step("game_quit", game_quit)

    def hud_first_frame():
        # A HUD text a script sets in start() (Play's first frame) and never
        # changes again must show; it used to stay blank.
        rel = "scripts/_smoke_hud.rhai"
        path = os.path.join(assets_dir, "scripts", "_smoke_hud.rhai")
        with open(path, "w", newline="\n", encoding="utf-8") as f:
            f.write('fn start() {\n    set_text("SmokeHud", "set in start");\n}\n')
        obj = call("spawn", {"kind": "empty", "name": "SmokeHud"})["id"]

        def shown():
            rows = rpc("world.query", {"data": {"components": ["bevy_ecs::name::Name", "bevy_ui::widget::text::Text"]}, "filter": {}})
            return [r["components"]["bevy_ui::widget::text::Text"] for r in rows
                    if r["components"]["bevy_ecs::name::Name"].startswith("SmokeHud")]

        try:
            call("add_component", {"entity": obj, "component": "HudText"})
            call("add_component", {"entity": obj, "component": "Script", "value": {"path": rel}})
            call("play")
            wait_for(lambda: call("info")["simulation"] == "Playing")
            ok("play", wait_for(lambda: shown() == ["set in start"], 5), f"HUD text set in start() shows: {shown()}")
            # The HUD's UI is findable while playing, and leads back to its object.
            roots = [r for r in call("find", {"component": "HudRoot"}) if r["name"].startswith("SmokeHud")]
            ok("find", len(roots) == 1, f"find component HudRoot lists the UI root: {roots}")
            if roots:
                owner = (comp(entity(roots[0]["id"]), "HudRoot") or {}).get("value", {}).get("owner")
                ok("find", owner == obj, f"HudRoot.owner is the HUD object ({owner} vs {obj})")
            names = [r["name"] for r in call("find", {"name": "SmokeHud"})]
            ok("find", "SmokeHud (HUD)" in names, f"UI nodes are scene objects (Hierarchy, find): {names}")
            # The game's UI in the Game view is listed by ui_find (and so is
            # a target for ui_click).
            call("set_view", {"view": "game"})

            def game_texts():
                try:
                    return [w for w in call("ui_find", {"text": "set in start"})["widgets"] if w["role"] == "game_text"]
                except Exception:
                    return []
            ok("ui_find", wait_for(lambda: bool(game_texts()), 5), f"ui_find lists the game's HUD text: {game_texts()}")
        finally:
            call("set_view", {"view": "scene"})
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            call("delete", {"entity": obj})
            discard(path)
    step("hud_first_frame", hud_first_frame)

    def logs():
        r = call("logs", {"limit": 5})
        ok("logs", isinstance(r["entries"], list) and len(r["entries"]) <= 5 and "next_seq" in r, "entries + next_seq")
        nxt = r["next_seq"]
        call("set_view", {"view": "scene"})
        r2 = call("logs", {"since": nxt})
        ok("logs", all(e["seq"] >= nxt for e in r2["entries"]), "since")
        r3 = call("logs", {"filter": "screenshot saved", "limit": 100})
        ok("logs", any("screenshot saved" in e["message"] for e in r3["entries"]), "filter finds the screenshot line")
        r4 = call("logs", {"level": "error"})
        ok("logs", all(e["level"] == "ERROR" for e in r4["entries"]), "level filter")
    step("logs", logs)

    # --- save / open ------------------------------------------------------------------------
    scratch = "scenes/_smoke/smoke_test"
    scratch_file = os.path.join(assets_dir, "scenes", "_smoke", "smoke_test.scn.ron")

    def save_open():
        r = call("save_scene", {"path": scratch})
        ok("save_scene", os.path.normcase(os.path.abspath(r["path"])) == os.path.normcase(os.path.abspath(scratch_file)), f"{r}")
        ok("save_scene", os.path.exists(scratch_file), "file written")
        info = call("info")
        ok("save_scene", info["scene_asset_path"] == "scenes/_smoke/smoke_test.scn.ron" and not info["unsaved_changes"], "now the current file, clean")
        call("rename", {"entity": "SmokeLamp", "name": "SmokeLamp2"})
        ok("save_scene", call("info")["unsaved_changes"], "dirty after an edit")
        call("save_scene")
        ok("save_scene", not call("info")["unsaved_changes"], "save without path")
        ok("list_scenes", "scenes/_smoke/smoke_test.scn.ron" in call("list_scenes"), "scratch scene listed")

        call("new_scene")
        ok("open_scene", find_one("SmokeCube") is None, "new scene is empty of smoke objects")
        r = call("open_scene", {"path": scratch})
        ok("open_scene", r["entities"] >= 9, f"opened {r}")
        ok("open_scene", find_one("SmokeLamp2") is not None and entity("SmokeGroup/SmokeCylinder")["parent"]["name"] == "SmokeGroup",
           "objects and hierarchy loaded")
        cube = comp(entity("SmokeCube"), "MaterialSpec")["value"]
        ok("open_scene", abs(cube["metallic"] - 0.5) < 1e-4, "material saved")
        ok("open_scene", "not found" in call_err("open_scene", {"path": "scenes/_smoke/missing"}), "missing scene error")
    step("save_scene", save_open)

    # --- a playing game's UI takes real (held) clicks in the Game view ----------------------
    def game_ui_clicks():
        # Session 4: a press held for frames, as a real click is, lost its
        # release to the editor, so the UI demo's controls never fired.
        call("open_scene", {"path": "scenes/ui_demo.scn.ron", "discard": True})
        try:
            call("set_view", {"view": "game"})
            call("play")
            wait_for(lambda: call("info")["simulation"] == "Playing")

            def game_text(text):
                try:
                    return [w for w in call("ui_find", {"text": text})["widgets"] if w["role"] == "game_text" and w["text"] == text]
                except Exception:
                    return []

            def logged(since, text):
                return any(text in e["message"] for e in call("logs", {"since": since})["entries"])

            def held_click(widget):
                x, y = widget["center"]
                call("ui_click", {"x": x, "y": y, "hold": 4})
                return ui_idle()

            ok("ui_click", wait_for(lambda: bool(game_text("Normal")), 5), "the demo's dropdown shows")
            since = call("logs", {"limit": 1})["next_seq"]
            held_click(game_text("Normal")[0])
            ok("ui_click", wait_for(lambda: bool(game_text("Hard")), 5), "a held click opens the game's dropdown")
            hard = game_text("Hard")
            if hard:
                held_click(hard[0])
                ok("ui_click", wait_for(lambda: logged(since, "Difficulty: Hard"), 5), "picking an option reaches the script")
            start = game_text("Start")
            ok("ui_click", bool(start), "the Start button shows")
            if start:
                held_click(start[0])
                ok("ui_click", wait_for(lambda: logged(since, "starts on Hard"), 5), "a held click on Start runs its On Click")
        finally:
            call("set_view", {"view": "scene"})
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            call("open_scene", {"path": scratch, "discard": True})
    step("ui_click", game_ui_clicks)

    # --- panels, profiler, code navigation ------------------------------------------------
    def show_tab():
        for tab in ["profiler", "code", "code_map", "console", "assets"]:
            ok("show_tab", call("show_tab", {"tab": tab}).get("tab") == tab, f"open {tab}")
        ok("show_tab", "unknown tab" in call_err("show_tab", {"tab": "nope"}), "bad tab error")
    step("show_tab", show_tab)

    def profiler():
        time.sleep(0.5)
        r = call("profiler")
        ok("profiler", r["fps"] > 0 and r["frame_ms"]["avg"] > 0, f"fps {r['fps']}")
        names = [p["phase"] for p in r["phases"]]
        ok("profiler", "Update" in names and "PostUpdate" in names, f"phases {names}")
        ok("profiler", r["world"]["entities"] > 0, "world stats")
        sh = r.get("shadows") or {}
        ok("profiler", sh.get("shadow_maps", -1) >= 6 * sh.get("point_lights", 0) + sh.get("spot_lights", 0) + sh.get("directional_lights", 0),
           f"shadow maps counted: {sh}")
    step("profiler", profiler)

    def code_navigation():
        # The index is built in the background; the sample's Rust scripts (src/) are always in the project.
        hits = []
        def found():
            hits[:] = call("find_symbol", {"query": "spin", "limit": 20})
            return any(h["file"].replace("\\", "/").endswith("src/spinner.rs") for h in hits)
        ok("find_symbol", wait_for(found, 15), f"script fn found ({len(hits)} hits)")
        script = next((h for h in hits if h["file"].replace("\\", "/").endswith("src/spinner.rs") and os.path.isfile(h["file"])), None)
        if script:
            src = call("read_source", {"path": script["file"], "line": script["line"], "context": 2})
            ok("read_source", ">" in src["text"] and src["total_lines"] > 0, "marked line in text")
            ok("read_source", src["start_line"] <= script["line"] <= src["end_line"], "window around line")
        ok("read_source", "not found" in call_err("read_source", {"path": "definitely_missing_file.rs"}), "missing file error")
        # A type outside the index: Bevy's in Cargo's registry, the editor's own in its workspace.
        ts = call("type_source", {"type": "Transform"})
        ok("type_source", ts["origin"] == "crate" and ts["path"].replace("\\", "/").endswith("components/transform.rs"), f"{ts}")
        src = call("read_source", {"path": ts["path"], "line": ts["line"], "context": 1})
        ok("read_source", "struct Transform" in src["text"], "reads the crate source type_source named")
        ok("type_source", call("type_source", {"type": "GameCamera"})["path"].replace("\\", "/").endswith("src/components.rs"), "the editor's own type")
        ok("type_source", "no source" in call_err("type_source", {"type": "zzz_crate::Nope"}), "unknown type error")
        ok("find_symbol", isinstance(call("find_symbol", {"query": "zzzz_no_such_symbol"}), list), "empty result is a list")
        uses = call("type_uses", {"type": "MaterialSpec"})
        pulse = [u for u in uses["uses"] if u["rel"].endswith("src/material_pulse.rs")]
        ok("type_uses", uses["type"] == "MaterialSpec" and uses["count"] == len(uses["uses"]), f"{uses['count']} uses")
        ok("type_uses", any(u["access"] == "writes" for u in pulse), f"material_pulse.rs writes it: {pulse}")
        ok("type_uses", call("type_uses", {"type": "ZzzNoSuchType"})["count"] == 0, "unknown type has no uses")
        refs = call("find_references", {"name": "Spinner"})
        demo = [r for r in refs["references"] if r["rel"].endswith("src/spinner.rs")]
        ok("find_references", any(r["declaration"] for r in demo) and any(not r["declaration"] for r in demo), f"declaration and a use: {demo}")
        ok("find_references", all("Spinner" in r["text"] for r in refs["references"]) and refs["count"] == len(refs["references"]), "every row shows the name")
        ok("find_references", call("find_references", {"name": "Script::zzz_no_such_name"})["count"] == 0, "a path uses its last segment; no match")
        ok("find_references", "not a name" in call_err("find_references", {"name": "2bad"}), "bad name error")
        call("find_references", {"name": "Spinner", "show": True})
        shown = lambda: any(w["text"] == "References to Spinner" for w in call("ui_find", {"text": "References to"})["widgets"])
        ok("find_references", wait_for(shown, 5), "show lists them in the Code tab")
        cmap = call("code_map")
        ok("code_map", cmap["system_count"] == sum(len(g["systems"]) for g in cmap["groups"]) or cmap["group_count"] > len(cmap["groups"]), f"{cmap['group_count']} groups, {cmap['system_count']} systems")
        ok("code_map", call("code_map", {"filter": "zzzz_no_such_thing"})["groups"] == [], "filter with no match")
        # (Rhai scripts are listed with what they read, write and send; the sample's scripts are Rust.)
        ok("code_map", isinstance(cmap["scripts"], list) and all("rel" in sc and "writes" in sc for sc in cmap["scripts"]), f"{len(cmap['scripts'])} Rhai scripts listed")
    step("find_symbol", code_navigation)

    # --- Session 3: import, model Inspector, rigs, Animator window ------------
    def session3():
        import shutil
        d = os.path.join(assets_dir, "_smoke_s3")
        moved_to = None

        def until_loaded(name, params, timeout=20.0):
            """Model methods answer 'still loading' until the model has loaded."""
            end = time.time() + timeout
            while True:
                try:
                    return call(name, params)
                except RpcError as e:
                    if ("loading" not in str(e) and "not loaded" not in str(e)) or time.time() > end:
                        raise
                    time.sleep(0.25)

        try:
            # Import from outside assets/ (what an Explorer drop does).
            src = os.path.join(assets_dir, "models", "Fox.glb")
            r = call("import_files", {"paths": [src], "folder": "_smoke_s3"})
            ok("import_files", r["imported"] == ["_smoke_s3/Fox.glb"] and os.path.isfile(os.path.join(d, "Fox.glb")), f"{r}")
            r = call("import_files", {"paths": [src], "folder": "_smoke_s3"})
            ok("import_files", r["imported"] == ["_smoke_s3/Fox 1.glb"], f"a taken name gets a number: {r}")
            # A drop over the Scene view goes into the folder the Assets panel shows (the one just imported into).
            call("show_tab", {"tab": "scene"})
            ok("drop_files", wait_for(lambda: call("info")["scene_view_rect"] is not None, 5), "the Scene view is drawn")
            x, y, w, h = call("info")["scene_view_rect"]
            tex = os.path.join(assets_dir, "textures", "checker.png")
            r = call("drop_files", {"paths": [tex], "x": x + w / 2, "y": y + h / 2})
            ok("drop_files", r["imported"] == ["_smoke_s3/checker.png"], f"into the shown folder: {r}")

            # The model Inspector and its preview.
            call("inspect_asset", {"path": "_smoke_s3/Fox.glb"})
            shown = lambda: (call("preview_state") or {}).get("ready") is True
            ok("inspect_asset", wait_for(shown, 10), "the preview shows the model")
            p = call("preview_state")
            ok("preview_state", p["model"] == "_smoke_s3/Fox.glb" and p["shown"] and p["clip"] is None, f"{p}")

            # Rig settings and a Generic retarget onto the copy (same skeleton).
            rig = until_loaded("model_rig", {"path": "_smoke_s3/Fox 1.glb"})
            ok("model_rig", rig["settings"]["animation_type"] == "Generic" and len(rig["nodes"]) > 10 and "Run" in rig["clips"], f"{ {k: rig[k] for k in ('settings', 'clips')} }")
            r = until_loaded("set_model_rig", {"path": "_smoke_s3/Fox 1.glb", "animation_type": "Generic", "root_node": ""})
            ok("set_model_rig", os.path.isfile(os.path.join(d, "Fox 1.glb.rig.ron")) and r["settings"]["animation_type"] == "Generic", "saved next to the model")
            r = until_loaded("retarget_check", {"source": "_smoke_s3/Fox.glb", "clip": "Run", "target": "_smoke_s3/Fox 1.glb"})
            ok("retarget_check", r["mode"] == "Generic" and r["matched_count"] > 10 and r["unmatched_count"] == 0, f"{ {k: r[k] for k in ('mode', 'matched_count', 'unmatched_count')} }")

            # The Animator window on the Fox's controller.
            until_loaded("open_animator", {"path": "animators/fox.animator.ron"})
            graph = lambda: until_loaded("animator_graph", {"path": "animators/fox.animator.ron"})
            ok("open_animator", wait_for(lambda: graph().get("visible") is True, 5), "the window draws the controller")
            g = graph()
            names = sorted(n["name"] for n in g["nodes"] if n["kind"] == "state")
            ok("animator_graph", names == ["Idle", "Run", "Walk"] and len(g["transitions"]) >= 4, f"{names} {len(g['transitions'])}")
            call("show_tab", {"tab": "scene"})
        finally:
            call("inspect_asset", {"path": "models/Fox.glb"})
            call("select", {"entities": []})
            if os.path.isdir(d):
                r = call("delete_asset", {"path": "_smoke_s3"})
                moved_to = r["moved_to"]
            if moved_to and os.sep + ".editor" + os.sep + "deleted" + os.sep in moved_to:
                discard(os.path.dirname(moved_to))
    step("import_files", session3)

    # --- Session 4: model parts, extract, texture settings, clip fields, Assets panel --------
    def session4():
        import shutil
        d = os.path.join(assets_dir, "_smoke_s4")
        moved_to = None
        align = None
        try:
            fox, tex, ctrl = "_smoke_s4/Fox.glb", "_smoke_s4/checker.png", "_smoke_s4/fox.animator.ron"
            srcs = [os.path.join(assets_dir, *p) for p in (("models", "Fox.glb"), ("textures", "checker.png"), ("animators", "fox.animator.ron"))]
            r = call("import_files", {"paths": srcs, "folder": "_smoke_s4"})
            ok("import_files", sorted(r["imported"]) == sorted([fox, tex, ctrl]), f"{r}")

            # A model's parts (Unity's sub-assets), and copies that can be edited.
            subs = call("model_sub_assets", {"path": fox})["sub_assets"]
            kinds = {(s["kind"], s["name"]) for s in subs}
            ok("model_sub_assets", ("Clip", "Walk") in kinds and {k for k, _ in kinds} >= {"Clip", "Material", "Mesh", "Skeleton"}, f"{sorted(kinds)}")
            r = call("duplicate_sub_asset", {"model": fox, "kind": "Clip", "name": "Walk"})
            ok("duplicate_sub_asset", r["file"] == "_smoke_s4/Walk.anim.glb" and r["clip_ref"] == "_smoke_s4/Walk.anim.glb#Walk" and os.path.isfile(os.path.join(d, "Walk.anim.glb")), f"{r}")
            clips = [s["name"] for s in call("model_sub_assets", {"path": r["file"]})["sub_assets"] if s["kind"] == "Clip"]
            ok("duplicate_sub_asset", clips == ["Walk"], f"the clip file holds that clip: {clips}")
            r = call("extract_textures", {"path": fox})
            ok("extract_textures", bool(r["textures"]) and all(os.path.isfile(os.path.join(assets_dir, t["file"])) for t in r["textures"]), f"{r}")
            r = call("extract_materials", {"path": fox})
            ok("extract_materials", bool(r["materials"]) and os.path.isfile(os.path.join(assets_dir, r["remap_file"]))
               and all(os.path.isfile(os.path.join(assets_dir, m["file"])) for m in r["materials"]), f"{r}")
            remap = call("model_sub_assets", {"path": fox})["remap"]
            ok("model_sub_assets", bool(remap), f"the slots are remapped to the extracted files: {remap}")

            # Texture Import Settings (Bevy's .meta file beside the image).
            r = call("texture_settings", {"path": tex})
            ok("texture_settings", r["settings_file"] is None and r["settings"]["filter_mode"] == "Trilinear", f"{ {k: r[k] for k in ('settings_file', 'settings')} }")
            r = call("set_texture_settings", {"path": tex, "filter_mode": "Point", "max_size": 32})
            ok("set_texture_settings", r["settings"]["filter_mode"] == "Point" and r["settings"]["max_size"] == 32
               and os.path.isfile(os.path.join(d, "checker.png.meta")), f"{r['settings']}")
            ok("set_texture_settings", "max_size" in call_err("set_texture_settings", {"path": tex, "max_size": 300}), "bad max size error")

            # Clip fields: the picker's list, a state's Motion by reference.
            r = call("clip_choices", {"controller": ctrl})
            ok("clip_choices", any(ref.endswith("#Walk") for ref in r["references"]) and r["groups"], f"{r['references'][:6]}")
            r = call("set_state_motion", {"path": ctrl, "state": "Run", "model": fox, "clip": "Run"})
            ok("set_state_motion", r["motion"]["clip"] == fox + "#Run" and r["motion"]["warning"] is None, f"{r}")
            with open(os.path.join(d, "fox.animator.ron"), encoding="utf-8") as f:
                ok("set_state_motion", '"_smoke_s4/Fox.glb#Run"' in f.read(), "saved as a full reference")

            # The Assets panel: multi-select, a model's parts as rows.
            call("show_tab", {"tab": "assets"})
            r = call("select_assets", {"paths": [fox, tex]})
            ok("select_assets", r["selected"] == [fox, tex] and r["active"] == tex, f"{r}")
            r = call("expand_model", {"path": fox, "expanded": True})
            ok("expand_model", r["expanded"] is True and any(s["kind"] == "Clip" for s in r["sub_assets"]), f"{ {k: r[k] for k in ('path', 'expanded')} }")
            part_rows = lambda: [row for row in call("assets_rows")["rows"] if row.get("sub_asset")]
            ok("assets_rows", wait_for(lambda: bool(part_rows()), 5), "the model's parts are rows under it")
            ok("select_assets", call("select_assets", {"paths": []})["selected"] == [], "[] deselects")

            # GameObject > Align With View.
            align = call("spawn", {"kind": "cube", "name": "SmokeAlign"})["id"]
            cam = call("camera")
            r = call("align_with_view", {"entities": [align]})
            ok("align_with_view", r["placed"] == 1 and close(r["objects"][0]["position"], cam["position"], 1e-2), f"{r} vs camera {cam['position']}")
        finally:
            if align is not None:
                call("delete", {"entity": align})
            call("expand_model", {"path": "models/Fox.glb", "expanded": False})
            call("inspect_asset", {"path": "models/Fox.glb"})
            if os.path.isdir(d):
                r = call("delete_asset", {"path": "_smoke_s4"})
                moved_to = r["moved_to"]
            if moved_to and os.sep + ".editor" + os.sep + "deleted" + os.sep in moved_to:
                discard(os.path.dirname(moved_to))
            call("show_tab", {"tab": "scene"})
    step("model_sub_assets", session4)

    # --- Level design: the Scatter brush (editor.scatter, scatter_erase, scatter_settings) ---
    def scatter():
        ground = group = None
        before = None
        try:
            # A temporary ground far from the sample scene: a 20 x 20 m slab, top at y = 0.5.
            ground = call("spawn", {"kind": "cube", "name": "SmokeScatterGround", "position": [300, 0, 300], "scale": [20, 1, 20]})["id"]
            stroke = {"palette": [{"primitive": "sphere", "weight": 1}], "center": [300, 0.5, 300], "radius": 4,
                      "count": 20, "min_spacing": 0.5, "scale": [0.5, 1.5], "seed": 7, "group": "SmokeScatter"}
            # The ground's mesh and bounds appear a frame or two after the spawn: wait until a dry run lands.
            dry = lambda: call("scatter", dict(stroke, dry_run=True))
            ok("scatter", wait_for(lambda: dry()["count"] > 0, 5), "a dry run finds the ground")
            a, b = dry(), dry()
            ok("scatter", a["objects"] == b["objects"] and a["dry_run"] and all("id" not in o for o in a["objects"]),
               "the same seed plans the same objects; a dry run spawns nothing")
            r = call("scatter", stroke)
            objs = r["objects"]
            ok("scatter", r["count"] == 20 and len(objs) == 20, f"20 placed: count {r['count']}, rejected {r['rejected']}")
            ok("scatter", [o["position"] for o in objs] == [o["position"] for o in a["objects"]], "the stroke placed what the dry run planned")
            group = r["group"]["id"] if r["group"] else None
            ok("scatter", r["group"] is not None and r["group"]["name"] == "SmokeScatter", f"under the group: {r['group']}")
            for o in objs:
                x, y, z = o["position"]
                s = o["scale"]
                # A unit sphere (radius 0.5) stands on the top face: its center is 0.5 * scale above it.
                ok("scatter", 0.5 - 1e-3 <= s <= 1.5 + 1e-3, f"scale {s} in [0.5, 1.5]")
                ok("scatter", abs(y - (0.5 + 0.5 * s)) < 2e-3, f"on the surface: y {y} for scale {s}")
                ok("scatter", (x - 300) ** 2 + (z - 300) ** 2 <= 4.0 ** 2 + 1e-3, f"inside the disc: {o['position']}")
            pts = [o["position"] for o in objs]
            closest = min(((p[0] - q[0]) ** 2 + (p[2] - q[2]) ** 2) ** 0.5 for i, p in enumerate(pts) for q in pts[i + 1:])
            ok("scatter", closest >= 0.5 - 1e-3, f"min spacing kept: closest pair {closest}")
            info = entity(objs[0]["id"])
            ok("scatter", comp(info, "ScatterInstance") is not None, "painted objects carry the ScatterInstance marker")
            # A second stroke over the same spot at a low density adds nothing (the disc is already full).
            r2 = call("scatter", dict({k: v for k, v in stroke.items() if k != "count"}, density=0.2, seed=8))
            ok("scatter", r2["count"] == 0, f"a full area takes no more: {r2['count']}")

            # The window's settings.
            before = call("scatter_settings")["settings"]
            r = call("scatter_settings", {"set": {"radius": 2.5, "palette": [{"primitive": "cube", "weight": 2}], "group": "none"}})
            st = r["settings"]
            ok("scatter_settings", st["radius"] == 2.5 and st["palette"] == [{"primitive": "cube", "weight": 2.0, "enabled": True}]
               and st["group"] == "none", f"{st}")
            ok("scatter_settings", "radius" in call_err("scatter_settings", {"set": {"radius": "big"}}), "a bad value is refused")

            # Erase: only scattered objects; the ground stays.
            r = call("scatter_erase", {"center": [300, 0.5, 300], "radius": 10, "group": group})
            ok("scatter_erase", r["erased"] == 20, f"erased {r['erased']}")
            ok("scatter_erase", entity(ground)["name"] == "SmokeScatterGround", "the hand-placed ground is not erased")
            r = call("scatter_erase", {"center": [300, 0.5, 300], "radius": 10})
            ok("scatter_erase", r["erased"] == 0, "nothing left")
        finally:
            if before is not None:
                call("scatter_settings", {"set": {k: before[k] for k in ("radius", "palette", "group")}})
            for e in (group, ground):
                if e is not None:
                    try:
                        call("delete", {"entity": e})
                    except RpcError:
                        pass
    step("scatter", scatter)
    # --- Splines: create, add knots, set, sample; a mesh and copies along one; SplineAnimate ----
    def splines():
        made = []
        try:
            r = call("spline_create", {"points": [[60, 0, 0], [63, 0, 2], [66, 0, 0]], "name": "SmokeSpline"})
            made.append(r["id"])
            ok("spline_create", r["count"] == 3 and close(r["knots"][0]["position"], [60, 0, 0]) and r["length"] > 6, f"{r}")
            ok("spline_create", close(entity(r["id"])["transform"]["position"], [60, 0, 0]), "the object sits at the first point")
            pts = call("spline_sample", {"entity": r["id"], "count": 5})["points"]
            ok("spline_sample", len(pts) == 5 and close(pts[0]["position"], [60, 0, 0]) and close(pts[-1]["position"], [66, 0, 0]), f"{pts}")
            a = call("spline_add_knot", {"entity": r["id"], "position": [69, 0, -2]})
            ok("spline_add_knot", a["index"] == 3 and a["count"] == 4 and close(a["knots"][3]["position"], [69, 0, -2]), f"{a}")
            b = call("spline_add_knot", {"entity": r["id"], "position": [57, 0, 0], "index": 0})
            ok("spline_add_knot", b["index"] == 0 and b["count"] == 5 and close(b["knots"][0]["position"], [57, 0, 0]), f"{b}")
            s = call("spline_set", {"entity": r["id"], "knots": [[60, 0, 0], [70, 0, 0]], "mode": "linear"})
            ok("spline_set", s["count"] == 2 and abs(s["length"] - 10) < 1e-2, f"{s}")
            mid = call("spline_sample", {"entity": r["id"], "t": 0.5})["points"][0]
            ok("spline_sample", close(mid["position"], [65, 0, 0]) and close(mid["tangent"], [1, 0, 0]), f"{mid}")
            ok("spline_set", "tangent mode" in call_err("spline_set", {"entity": r["id"], "knots": [[0, 0, 0]], "mode": "wavy"}), "bad mode error")
            # editor.spawn kind spline: the default curve.
            two = call("spawn", {"kind": "spline", "name": "SmokeSpline2", "position": [60, 0, 6]})
            made.append(two["id"])
            ok("spawn", comp(entity(two["id"]), "Spline") is not None, "kind spline has a Spline")
            # A road mesh along one, copies along the other (built from the components).
            call("add_component", {"entity": r["id"], "component": "SplineExtrude", "value": {"shape": {"Road": {"width": 2.0, "thickness": 0.1}}}})
            call("add_component", {"entity": two["id"], "component": "SplineInstantiate", "value": {"spacing": "Count", "count": 4}})
            ok("spline_set", wait_for(lambda: comp(entity(r["id"]), "Mesh3d") is not None, 3), "SplineExtrude builds a mesh")
            ok("spline_set", wait_for(lambda: comp(entity(two["id"]), "SplineCopies") is not None, 3), "SplineInstantiate makes its copies")
            # SplineAnimate carries an object along the spline while playing.
            rider = call("spawn", {"kind": "cube", "name": "SmokeRider", "position": [0, 5, 0]})["id"]
            made.append(rider)
            call("add_component", {"entity": rider, "component": "SplineAnimate", "value": {"spline": r["name"], "duration": 0.5, "loop_mode": "Once"}})
            call("play")
            ok("spline_sample", wait_for(lambda: call("info")["simulation"] == "Playing"), "playing")
            ok("spline_sample", wait_for(lambda: close(entity(rider)["transform"]["position"], [70, 0, 0], 1e-2), 5),
               f"SplineAnimate carries the rider to the end: {entity(rider)['transform']['position']}")
            call("stop")
            ok("spline_sample", wait_for(lambda: call("info")["simulation"] == "Editing"), "stopped")
            ok("spline_sample", close(entity(rider)["transform"]["position"], [0, 5, 0]), "Stop puts the rider back")
        finally:
            call("stop")
            wait_for(lambda: call("info")["simulation"] == "Editing")
            for e in made:
                try:
                    call("delete", {"entity": e})
                except Exception:
                    pass
    step("spline_create", splines)
    # --- Terrain: create, generate, brush, height, layers (temp data file in _smoke_terrain) --------
    def terrain():
        import shutil
        d = os.path.join(assets_dir, "_smoke_terrain")
        moved_to = None
        tid = None
        try:
            r = call("terrain_create", {"name": "SmokeTerrain", "size": [64, 32], "max_height": 20, "resolution": 65,
                                        "position": [0, 0, 0], "folder": "_smoke_terrain", "select": False})
            tid = r["id"]
            data_file = os.path.join(assets_dir, *r["data"].split("/"))
            ok("terrain_create", r["data"] == "_smoke_terrain/SmokeTerrain.terrain" and r["resolution"] == 65
               and os.path.isfile(data_file), f"{r}")
            ok("terrain_create", os.path.getsize(data_file) == 16 + 65 * 65 * 6, f"file size {os.path.getsize(data_file)}")
            ok("terrain_create", comp(entity(tid), "Terrain") is not None, "the object has its Terrain")
            ok("terrain_create", "resolution" in call_err("terrain_create", {"resolution": 100, "folder": "_smoke_terrain"}), "bad resolution")

            height = lambda x, z: call("terrain_height", {"x": x, "z": z, "entity": tid})["height"]
            h = call("terrain_height", {"x": 32, "z": 16})
            ok("terrain_height", abs(h["height"]) < 1e-3 and h["entity"]["id"] == tid and close(h["normal"], [0, 1, 0]), f"{h}")
            ok("terrain_height", "no terrain" in call_err("terrain_height", {"x": -50, "z": 0}), "off the terrain")

            # Generate: flat at 5 m, then hills; undo goes back to flat.
            r = call("terrain_generate", {"entity": tid, "kind": "flat", "height": 5})
            ok("terrain_generate", close(r["height_range"], [5, 5], 1e-2), f"{r}")
            r = call("terrain_generate", {"entity": tid, "kind": "noise", "seed": 3, "height": 10, "scale": 20})
            lo, hi = r["height_range"]
            ok("terrain_generate", 0 <= lo < hi <= 10.01, f"{r}")
            call("undo")
            ok("terrain_generate", abs(height(10, 10) - 5) < 1e-2, f"undo restores the flat terrain: {height(10, 10)}")

            # Brushes: each call is one stroke and one undo step.
            r = call("terrain_brush", {"entity": tid, "tool": "raise", "points": [[32, 16]] * 3, "radius": 4, "strength": 2, "hardness": 1})
            ok("terrain_brush", r["dabs"] == 3 and r["changed"] is not None and abs(height(32, 16) - 11) < 1e-2, f"{r} {height(32, 16)}")
            call("terrain_brush", {"entity": tid, "tool": "set_height", "points": [[32, 16]], "radius": 6, "height": 5, "hardness": 1})
            ok("terrain_brush", abs(height(32, 16) - 5) < 1e-2, f"set_height: {height(32, 16)}")
            r = call("terrain_brush", {"entity": tid, "tool": "smooth", "points": [[32, 16]]})
            ok("terrain_brush", r["dabs"] == 1, f"smooth: {r}")
            call("terrain_brush", {"entity": tid, "tool": "lower", "points": [[10, 10]], "radius": 3, "strength": 1, "hardness": 1})
            ok("terrain_brush", abs(height(10, 10) - 4) < 1e-2, f"lower: {height(10, 10)}")
            call("undo")
            ok("terrain_brush", abs(height(10, 10) - 5) < 1e-2, f"undo of a stroke: {height(10, 10)}")
            ok("terrain_brush", "layer" in call_err("terrain_brush", {"entity": tid, "tool": "paint", "points": [[5, 5]]}), "paint needs a layer")

            # Layers, then paint one.
            ok("terrain_layers", call("terrain_layers", {"entity": tid})["layers"] == [], "a new terrain has none")
            r = call("terrain_layers", {"entity": tid, "set": ["textures/checker.png",
                                                              {"texture": "textures/checker.png", "tile_size": 4, "smoothness": 0.5}]})
            ok("terrain_layers", len(r["layers"]) == 2 and r["layers"][1]["tile_size"] == [4, 4] and r["layers"][1]["smoothness"] == 0.5, f"{r}")
            ok("terrain_layers", "at most" in call_err("terrain_layers", {"entity": tid, "set": ["textures/checker.png"] * 5}), "four layers at most")
            with open(data_file, "rb") as f:
                before = f.read()
            r = call("terrain_brush", {"entity": tid, "tool": "paint", "layer": 1, "points": [[20, 10], [24, 10]], "radius": 3})
            with open(data_file, "rb") as f:
                after = f.read()
            ok("terrain_brush", r["dabs"] == 2 and r["changed"] is not None and before != after, f"paint saved the file: {r}")
        finally:
            if tid is not None:
                call("delete", {"entity": tid})
            if os.path.isdir(d):
                r = call("delete_asset", {"path": "_smoke_terrain"})
                moved_to = r["moved_to"]
            if moved_to and os.sep + ".editor" + os.sep + "deleted" + os.sep in moved_to:
                discard(os.path.dirname(moved_to))
    step("terrain_create", terrain)
    # --- ProBuilder modeling: shapes, element edits, raw data, ProBuilderize, export, the element tool ----
    def promesh():
        import shutil
        d = os.path.join(assets_dir, "_smoke_pb")
        made = []
        moved_to = None
        try:
            r = call("promesh_create", {"shape": "cube", "params": {"size": 2}, "name": "SmokePB", "position": [30, 1, 30]})
            made.append(r["id"])
            ok("promesh_create", r["vertices"] == 8 and r["faces"] == 6 and r["closed"] and r["shape"] == "cube"
               and close(r["params"]["size"], [2, 2, 2]), f"{r}")
            for shape in ["plane", "cylinder", "cone", "sphere", "torus", "stairs", "curved_stairs", "arch", "pipe", "prism", "door"]:
                s = call("promesh_create", {"shape": shape, "position": [30, 0, 40], "select": False})
                made.append(s["id"])
                ok("promesh_create", s["faces"] > 0 and (s["closed"] or shape == "plane"), f"{shape}: {s}")
            ok("promesh_create", "unknown shape" in call_err("promesh_create", {"shape": "teapot"}), "bad shape error")
            ok("promesh_create", "unknown parameter" in call_err("promesh_create", {"shape": "cube", "params": {"radius": 1}}), "bad parameter error")

            info = call("promesh_info", {"entity": r["id"]})
            ok("promesh_info", info["vertices"] == 8 and info["faces"] == 6 and info["closed"] and abs(info["volume"] - 8.0) < 1e-3
               and info["shape"]["shape"] == "cube" and len(info["face_list"]) == 6, f"{ {k: info[k] for k in ('vertices', 'faces', 'closed', 'volume', 'shape')} }")
            top = [f["index"] for f in info["face_list"] if f["normal"][1] > 0.99][0]

            e = call("promesh_edit", {"entity": r["id"], "op": "extrude", "faces": [top], "amount": 1})
            ok("promesh_edit", e["vertices"] == 12 and e["faces"] == 10 and e["closed"] and e["selected"]["faces"] == [top], f"{e}")
            info = call("promesh_info", {"entity": r["id"]})
            ok("promesh_edit", info["shape"] is None and abs(info["volume"] - 12.0) < 1e-3, f"the shape is baked, the box is taller: {info['volume']}")
            e = call("promesh_edit", {"entity": r["id"], "op": "inset", "faces": [top], "amount": 0.25})
            ok("promesh_edit", e["faces"] == 14 and e["closed"], f"inset: {e}")
            e = call("promesh_edit", {"entity": r["id"], "op": "subdivide", "faces": [top]})
            ok("promesh_edit", len(e["selected"]["faces"]) == 4 and e["closed"], f"subdivide: {e}")
            ok("promesh_edit", "select faces" in call_err("promesh_edit", {"entity": r["id"], "op": "inset"}), "an op without faces says so")
            call("undo")
            ok("promesh_edit", call("promesh_info", {"entity": r["id"]})["faces"] == 14, "each edit is one undo step")

            # Raw data: a tetrahedron, counter-clockwise from outside.
            t = call("promesh_set", {"name": "SmokeTetra", "position": [34, 0, 30], "positions": [[0, 0, 0], [1, 0, 0], [0, 0, 1], [0, 1, 0]],
                                     "faces": [[0, 1, 2], [0, 3, 1], [0, 2, 3], [1, 3, 2]]})
            made.append(t["id"])
            ok("promesh_set", t["vertices"] == 4 and t["faces"] == 4 and t["closed"], f"{t}")
            ok("promesh_set", "position 9" in call_err("promesh_set", {"entity": t["id"], "positions": [[0, 0, 0], [1, 0, 0], [0, 1, 0]], "faces": [[0, 1, 9]]}), "bad index error")
            info = call("promesh_info", {"entity": t["id"], "positions": True})
            ok("promesh_info", info["closed"] and len(info["positions"]) == 4 and abs(info["volume"] - 1 / 6) < 1e-3, f"{info['volume']}")

            # ProBuilderize a primitive.
            c = call("spawn", {"kind": "cube", "name": "SmokePBize", "position": [36, 0.5, 30]})
            made.append(c["id"])
            b = call("probuilderize", {"entity": c["id"]})
            ok("probuilderize", b["vertices"] == 8 and b["faces"] == 6 and b["closed"], f"{b}")
            ok("probuilderize", "already" in call_err("probuilderize", {"entity": c["id"]}), "a second time says so")
            dd = call("promesh_edit", {"entity": c["id"], "op": "detach", "faces": [0]})
            ok("promesh_edit", dd["faces"] == 5 and dd["new_object"]["faces"] == 1, f"detach: {dd}")
            made.append(dd["new_object"]["id"])

            # Export to GLB.
            x = call("promesh_export", {"entity": r["id"], "path": "_smoke_pb/box.glb"})
            ok("promesh_export", x["path"] == "_smoke_pb/box.glb" and x["bytes"] > 100 and os.path.isfile(os.path.join(d, "box.glb")), f"{x}")

            # The Scene view's element tool: on, a face selected, its gizmo drawn.
            call("show_tab", {"tab": "scene"})
            call("focus", {"entity": r["id"]})
            sel = call("promesh_selection", {"entity": r["id"], "faces": [top]})
            ok("promesh_selection", sel["editing"]["id"] == r["id"] and sel["mode"] == "face" and sel["selected"]["faces"] == [top], f"{sel}")
            ok("promesh_selection", wait_for(lambda: call("promesh_selection")["pivot_screen"] is not None, 5), "the gizmo sits at the selection")
            ok("promesh_info", call("promesh_info", {"entity": r["id"], "face_list": False})["editing"] is True, "editing flag")
            off = call("promesh_selection", {"edit": False})
            ok("promesh_selection", off["editing"] is None, f"{off}")
        finally:
            call("promesh_selection", {"edit": False})
            for e in made:
                try:
                    call("delete", {"entity": e})
                except RpcError:
                    pass
            if os.path.isdir(d):
                r = call("delete_asset", {"path": "_smoke_pb"})
                moved_to = r["moved_to"]
            if moved_to and os.sep + ".editor" + os.sep + "deleted" + os.sep in moved_to:
                discard(os.path.dirname(moved_to))
    step("promesh_create", promesh)
    # --- Mesh Boolean (ProBuilder's Boolean tool) ----------------------------
    def mesh_boolean():
        names = ["SmokeBoolA", "SmokeBoolB", "SmokeBoolC", "SmokeBoolD", "Boolean (Subtract)", "SmokeBoolUnion"]
        try:
            a = call("spawn", {"kind": "cube", "name": "SmokeBoolA", "position": [40, 0.5, 40]})["id"]
            b = call("spawn", {"kind": "cube", "name": "SmokeBoolB", "position": [40.5, 1.0, 40.5]})["id"]
            # A cube minus a cube over one corner: 3 whole faces, 3 L-shaped ones, 3 walls of the cut.
            r = call("mesh_boolean", {"a": a, "b": b, "op": "subtract"})
            ok("mesh_boolean", r["entity"]["name"] == "Boolean (Subtract)" and r["faces"] == 9 and r["originals"] == "hidden"
               and r["a_faces"] >= 6 and r["b_faces"] >= 6, f"{r}")
            res = r["entity"]["id"]
            ok("mesh_boolean", [s["id"] for s in call("info")["selection"]] == [res], "the result is selected")
            ok("mesh_boolean", comp(entity(res), "ProMesh") is not None, "the result has an editable mesh")
            # One undo step takes it all back.
            call("undo")
            ok("mesh_boolean", find_one("Boolean (Subtract)") is None and find_one("SmokeBoolA") is not None, "undo removes the result")
            # Errors: an unknown op, the same object twice.
            ok("mesh_boolean", "unknown op" in call_err("mesh_boolean", {"a": "SmokeBoolA", "b": "SmokeBoolB", "op": "xor"}), "bad op error")
            ok("mesh_boolean", "same object" in call_err("mesh_boolean", {"a": "SmokeBoolA", "b": "SmokeBoolA", "op": "union"}), "same object error")
            # Union without keeping the originals: they are deleted.
            call("spawn", {"kind": "cube", "name": "SmokeBoolC", "position": [44, 0.5, 40]})
            call("spawn", {"kind": "cube", "name": "SmokeBoolD", "position": [44.5, 0.5, 40]})
            # (A 1.5 x 1 x 1 box: 6 faces, or 10 when the cubes' UVs don't continue
            # across the seam, which keeps the two halves of a side apart.)
            r = call("mesh_boolean", {"a": "SmokeBoolC", "b": "SmokeBoolD", "op": "union", "keep_originals": False, "name": "SmokeBoolUnion"})
            ok("mesh_boolean", r["entity"]["name"] == "SmokeBoolUnion" and r["faces"] in (6, 10) and r["originals"] == "deleted"
               and find_one("SmokeBoolC") is None and find_one("SmokeBoolD") is None, f"{r}")
        finally:
            for name in names:
                hit = find_one(name)
                if hit:
                    call("delete", {"entity": hit["id"]})
    step("mesh_boolean", mesh_boolean)
    # NavMesh: a temp floor and a wall under a surface that bakes its children;
    # the path from one side of the wall to the other goes around it.
    def navmesh():
        rel_dir = "_smoke_nav"
        d = os.path.join(assets_dir, rel_dir)
        surface = None
        try:
            surface = call("spawn", {"kind": "navmesh_surface", "name": "SmokeNavSurface"})["id"]
            call("set_component", {"entity": surface, "component": "NavMeshSurface",
                                   "value": {"collect": "Children", "data": rel_dir + "/smoke.navmesh"}})
            call("spawn", {"kind": "plane", "name": "SmokeNavFloor", "position": [300, 0, 300], "parent": surface})
            call("spawn", {"kind": "cube", "name": "SmokeNavWall", "position": [300, 1, 300], "scale": [1, 2, 4], "parent": surface})
            r = call("navmesh_bake", {"entity": surface})
            b = r["baked"][0]
            ok("navmesh_bake", b["file"] == rel_dir + "/smoke.navmesh" and b["polygons"] > 1 and b["objects"] == 2
               and os.path.isfile(os.path.join(d, "smoke.navmesh")), f"{b}")
            ok("navmesh_bake", "navmesh" in call_err("navmesh_bake", {"entity": "SmokeNavFloor"}).lower(), "not a surface")
            r = call("navmesh_path", {"from": [296, 0, 300], "to": [304, 0, 300]})
            far = max(abs(p[2] - 300) for p in r["path"]) if r["path"] else 0
            ok("navmesh_path", r["found"] and r["corners"] >= 3 and far > 2.5 and r["length"] > 8.5, f"around the wall: {r}")
            ok("navmesh_path", r["links"] == [], f"no links round the wall: {r['links']}")
            r = call("navmesh_path", {"from": [296, 0, 300], "to": [380, 0, 300]})
            ok("navmesh_path", r["found"] is False and r["path"] == [], f"off the mesh: {r}")
            ok("navmesh_path", "not areas" in call_err("navmesh_path", {"from": [296, 0, 300], "to": [304, 0, 300],
                                                                       "avoid_areas": ["NoSuchArea"]}), "unknown area")
            # A NavMeshLink over the wall: the path hops over it (the link snaps when the next frame runs).
            link = call("spawn", {"kind": "navmesh_link", "name": "SmokeNavLink", "position": [300, 0, 300], "parent": surface})["id"]
            call("set_component", {"entity": link, "component": "NavMeshLink",
                                   "value": {"start": [-1.6, 0, 0], "end": [1.6, 0, 0], "motion": "Straight"}})
            hop = {}

            def hops():
                hop["r"] = call("navmesh_path", {"from": [296, 0, 300], "to": [304, 0, 300]})
                return len(hop["r"]["links"]) == 1
            ok("navmesh_path", wait_for(hops) and hop["r"]["links"][0]["kind"] == "placed"
               and hop["r"]["links"][0]["object"]["id"] == link and hop["r"]["length"] < 9.0, f"over the link: {hop.get('r')}")
            avoided = call("navmesh_path", {"from": [296, 0, 300], "to": [304, 0, 300], "avoid_areas": ["Walkable"]})
            ok("navmesh_path", avoided["found"] is False, f"every area avoided: {avoided}")
            info = call("navmesh_info", {"show": True, "point": [296, 0, 300]})
            mine = [s for s in info["surfaces"] if s["entity"]["id"] == surface]
            ok("navmesh_info", info["show"] is True and mine and mine[0]["loaded"] and mine[0]["polygons"] == b["polygons"]
               and info["point"]["on_mesh"] is True, f"{info['show']} {mine} {info['point']}")
            ok("navmesh_info", call("navmesh_info", {"show": False})["show"] is False, "Show NavMesh off again")
            info = call("navmesh_info", {})
            mine = [s for s in info["surfaces"] if s["entity"]["id"] == surface]
            linked = [lo for lo in info["link_objects"] if lo["entity"]["id"] == link]
            ok("navmesh_info", mine and any(lk["kind"] == "placed" for lk in mine[0]["links"]) and linked
               and linked[0]["connected_surfaces"] and [a["name"] for a in info["areas"]][:3] == ["Walkable", "Not Walkable", "Jump"],
               f"links and areas: {mine and mine[0]['links']} {linked} {info['areas']}")
        finally:
            if surface is not None:
                try:
                    call("delete", {"entity": surface})
                except Exception:
                    pass
            nav_file = os.path.join(d, "smoke.navmesh")
            if os.path.isfile(nav_file):
                discard(nav_file)
            if os.path.isdir(d) and not os.listdir(d):
                discard(d)
    step("navmesh_bake", navmesh)
    # --- Animation Rigging: a chain IK on the Fox's leg reaches a temp target ----------
    def ik():
        fox = None
        target = None
        try:
            fox = call("spawn", {"kind": "model", "path": "models/Fox.glb", "name": "SmokeIkFox", "position": [60, 0, 60], "select": False})["id"]
            # The model spawns its skeleton a few frames later: ik_add says 'still loading' until then.
            end = time.time() + 20.0
            while True:
                try:
                    r = call("ik_add", {"entity": fox, "kind": "chain", "tip": "b_LeftFoot02_018", "length": 3, "create_target": True})
                    break
                except RpcError as e:
                    if "loading" not in str(e) or time.time() > end:
                        raise
                    time.sleep(0.25)
            ok("ik_add", r["kind"] == "ChainIK" and r["problem"] is None and len(r["bones"]) == 4, f"{ {k: r.get(k) for k in ('kind', 'problem', 'bones')} }")
            ok("ik_add", r["bones"][0]["path"].endswith("b_LeftLeg01_015") and r["bones"][-1]["path"].endswith("b_LeftFoot02_018"), f"{r['bones']}")
            target = r["target"]["entity"]
            ok("ik_add", target is not None and r["target"]["name"].startswith("IK Target"), f"{r['target']}")
            ok("ik_add", "already has a ChainIK" in call_err("ik_add", {"entity": fox, "kind": "chain", "tip": "b_LeftFoot02_018"}), "a second chain without a name is refused")
            ok("ik_add", "no bone" in call_err("ik_add", {"entity": fox, "kind": "two_bone", "tip": "NoSuchBone"}), "an unknown bone is an error")

            # Move the target somewhere reachable: 80% of the way from the root to the tip, a bit sideways.
            root = r["bones"][0]["position"]
            tip = r["bones"][-1]["position"]
            pts = [b["position"] for b in r["bones"]]
            length = sum(sum((b[i] - a[i]) ** 2 for i in range(3)) ** 0.5 for a, b in zip(pts, pts[1:]))
            goal = [root[i] + (tip[i] - root[i]) * 0.8 for i in range(3)]
            goal[0] += length * 0.1
            call("set_transform", {"entity": target, "position": goal})
            tolerance = max(length * 0.01, 1e-3)

            def reached():
                info = call("ik_info", {"entity": fox})
                c = [x for x in info["constraints"] if x["kind"] == "ChainIK"]
                return c and c[0]["reach_error"] is not None and c[0]["reach_error"] <= tolerance and close(c[0]["target"]["position"], goal, tolerance)

            ok("ik_info", wait_for(reached, 5), "the foot reaches the moved target")
            c = [x for x in call("ik_info", {"entity": fox})["constraints"] if x["kind"] == "ChainIK"][0]
            ok("ik_info", close(c["tip_position"], goal, tolerance) and c["model"] == fox, f"tip {c['tip_position']} goal {goal} error {c['reach_error']} (tolerance {tolerance})")
            # The leg keeps its bone lengths.
            pts2 = [b["position"] for b in c["bones"]]
            length2 = sum(sum((b[i] - a[i]) ** 2 for i in range(3)) ** 0.5 for a, b in zip(pts2, pts2[1:]))
            ok("ik_info", abs(length2 - length) <= tolerance, f"chain length {length} -> {length2}")
        finally:
            if target is not None:
                call("delete", {"entity": target})
            if fox is not None:
                call("delete", {"entity": fox})
    step("ik_add", ik)

    def input_interactions():
        # Interactions on an action and on one binding, the wheel as a button: written through
        # set_project_settings, read back by input_actions, bad ones refused.
        path = os.path.join(project_dir, "project.ron")
        original = open(path, encoding="utf-8", newline="").read()
        s = call("project_settings")["settings"]
        try:
            acts = [a for a in s["input"]["actions"] if a["name"] != "SmokeSlash"]
            slash = {"name": "SmokeSlash", "kind": "Button",
                     "bindings": [{"MouseButton": "Left"}, {"Key": "KeyK"}, {"MouseWheel": "Down"}],
                     "interactions": [{"Tap": {"duration": 0.2}}, {"Hold": {}}],
                     "binding_interactions": [{"binding": 1, "interactions": [{"MultiTap": {"hold_last_tap": True}}]}]}
            r = call("set_project_settings", {"input": {"actions": acts + [slash]}})
            ok("set_project_settings", r["changed"] == ["input"], f"interactions saved: {r['changed']}")
            got = [a for a in call("input_actions")["actions"] if a["name"] == "SmokeSlash"]
            ok("input_actions", len(got) == 1 and [list(i)[0] for i in got[0]["interactions"]] == ["Tap", "Hold"]
               and got[0]["interactions"][1]["Hold"]["duration"] == 0.4
               and got[0]["binding_interactions"][0]["binding"] == 1
               and got[0]["binding_interactions"][0]["interactions"][0]["MultiTap"]["tap_count"] == 2
               and {"MouseWheel": "Down"} in got[0]["bindings"], f"Unity's defaults filled in: {got}")
            ok("input_actions", got[0]["phase"] == "Waiting" and got[0]["performed_by"] is None
               and got[0]["history"]["performed"] == 0 and got[0]["directions"] == [], f"idle: {got}")
            bad = dict(slash, binding_interactions=[{"binding": 7, "interactions": [{"Hold": {}}]}])
            err = call_err("set_project_settings", {"input": {"actions": acts + [bad]}})
            ok("set_project_settings", "binding 7" in err, f"a binding index past the bindings is refused: {err}")
            bad = dict(slash, interactions=[{"Tap": {"duration": 0}}])
            err = call_err("set_project_settings", {"input": {"actions": acts + [bad]}})
            ok("set_project_settings", "duration" in err, f"a zero tap time is refused: {err}")
        finally:
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write(original)
            call("refresh")
        ok("input_actions", wait_for(lambda: not [a for a in call("input_actions")["actions"] if a["name"] == "SmokeSlash"], 5),
           "input set back")
    step("input_actions", input_interactions)

    # --- Scene queries: a temp floor with a collider, a mesh-only box, a crate dropped onto the
    # floor, a beam placed between two points, a spawn with components; all at x, z = 500.
    def scene_queries():
        made = []

        def spawn(params):
            r = call("spawn", dict(params, select=False))
            made.append(r["id"])
            return r

        try:
            floor = spawn({"kind": "cube", "name": "SmokeQFloor", "position": [500, -0.5, 500], "scale": [10, 1, 10],
                           "components": {"Collider3d": {}}})
            ok("spawn", floor.get("components") and "Collider3d" in floor["components"][0], f"components applied: {floor}")
            floor = floor["id"]
            r = call("raycast", {"origin": [500, 10, 500]})
            ok("raycast", r["hit"] and r["entity"]["id"] == floor and abs(r["point"][1]) < 1e-3 and close(r["normal"], [0, 1, 0])
               and abs(r["distance"] - 10) < 1e-3 and r["source"] == "collider", f"down onto the floor: {r}")
            r = call("raycast", {"origin": [500, 10, 500], "max_distance": 20, "exclude": [floor]})
            ok("raycast", r["hit"] is False, f"the floor excluded: {r}")
            r = call("raycast", {"origin": [500, 10, 500], "layers": ["Ignore Raycast"]})
            ok("raycast", r["hit"] is False, f"only Ignore Raycast: {r}")
            ok("raycast", "no layer named" in call_err("raycast", {"origin": [500, 10, 500], "layers": ["NoSuchLayer"]}), "unknown layer")
            # A box without a collider is found by its mesh (once Bevy has its bounds: next frame).
            box = spawn({"kind": "cube", "name": "SmokeQMeshBox", "position": [503, 0.5, 503]})["id"]
            ok("raycast", wait_for(lambda: call("raycast", {"origin": [503, 10, 503]}).get("source") == "mesh"), "a mesh-only box is hit by its mesh")
            r = call("raycast", {"origin": [503, 10, 503]})
            ok("raycast", r["entity"]["id"] == box and abs(r["point"][1] - 1) < 1e-3, f"{r}")
            ok("raycast", call("raycast", {"origin": [503, 10, 503], "meshes": False})["entity"]["id"] == floor, "meshes off: the floor")

            r = call("overlap", {"shape": "sphere", "center": [500, -0.1, 500], "radius": 0.2})
            ok("overlap", r["count"] == 1 and r["entities"][0]["id"] == floor and r["entities"][0]["by"] == "collider", f"{r}")
            r = call("overlap", {"shape": "box", "center": [503, 0.5, 503], "size": [0.5, 0.5, 0.5]})
            ids = {e["id"]: e["by"] for e in r["entities"]}
            ok("overlap", ids.get(box) == "bounds" and floor not in ids, f"the mesh box by its bounds, not the floor: {r}")
            r = call("overlap", {"shape": "capsule", "point1": [500, 3, 500], "point2": [501, 3, 500], "radius": 0.5})
            ok("overlap", r["count"] == 0, f"nothing in the air: {r}")

            b = call("bounds", {"entity": floor})
            ok("bounds", close(b["min"], [495, -1, 495]) and close(b["max"], [505, 0, 505]) and b["colliders"]["count"] == 1, f"{b}")

            crate = spawn({"kind": "cube", "name": "SmokeQCrate", "position": [501, 5, 498], "components": {"Collider3d": {}}})["id"]
            r = call("drop_to_ground", {"entities": [crate]})
            o = r["objects"][0]
            ok("drop_to_ground", r["moved"] == 1 and o["moved"] and abs(o["to"][1] - 0.5) < 1e-3 and o["ground"]["id"] == floor, f"{r}")
            lost = spawn({"kind": "cube", "name": "SmokeQLost", "position": [900, 5, 900]})["id"]
            ok("drop_to_ground", "nothing was moved" in call_err("drop_to_ground", {"entity": lost}), "nothing below")

            beam = spawn({"kind": "cube", "name": "SmokeQBeam"})["id"]
            r = call("place_between", {"entity": beam, "from": [500, 0, 504], "to": [500, 2, 496], "thickness": 0.4, "anchor": "top"})
            length = math.sqrt(4 + 64)
            ok("place_between", abs(r["scale"][2] - length) < 1e-3 and abs(r["scale"][1] - 0.4) < 1e-4 and abs(r["length"] - length) < 1e-3, f"{r}")
            r = spawn({"kind": "cube", "name": "SmokeQRail", "from": [510, 1, 500], "to": [514, 1, 500], "thickness": 0.1, "width": 0.1})
            ok("spawn", r.get("placed") and abs(r["placed"]["scale"][2] - 4) < 1e-3 and close(r["placed"]["position"], [512, 1, 500]), f"spawn from/to: {r}")
            err = call_err("spawn", {"kind": "cube", "name": "SmokeQBad", "components": {"NoSuchComponentType": {}}})
            ok("spawn", "removed again" in err and find_one("SmokeQBad") is None, f"a bad component undoes the spawn: {err}")
        finally:
            for e in made:
                try:
                    call("delete", {"entity": e})
                except Exception:
                    pass
    step("raycast", scene_queries)

    # --- scenes keep components of unknown types; data assets ----------------------------
    def ids_in_order(text):
        # Entity ids change when a scene is opened again: number them in order of appearance.
        seen = {}
        return re.sub(r"\b\d{8,}\b", lambda m: str(seen.setdefault(m.group(0), len(seen))), text)

    def missing_and_data():
        rel = "scenes/_smoke/missing_types"
        path = os.path.join(assets_dir, "scenes", "_smoke", "missing_types.scn.ron")
        call("new_scene")
        call("spawn", {"kind": "empty", "name": "SmokeMissing"})
        call("save_scene", {"path": rel})
        text = open(path, encoding="utf-8", newline="").read()
        # A game's component this editor doesn't have, written as that game's editor writes it
        # (sorted last among the object's components).
        i = text.index('        "bevy_ecs::name::Name": "SmokeMissing",\n')
        j = text.index("      },\n", i)
        foreign = '        "zz_smoke_game::Thing": (\n          speed: 2.0,\n          tags: ["a", "b"],\n        ),\n'
        text2 = text[:j] + foreign + text[j:]
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(text2)
        call("open_scene", {"path": rel})
        missing = entity("SmokeMissing").get("missing") or []
        ok("entity", len(missing) == 1 and missing[0]["type"] == "zz_smoke_game::Thing" and "speed: 2.0" in missing[0]["ron"]
           and missing[0]["reason"] == "unknown type", f"the unknown component is listed as missing: {missing}")
        call("save_scene")
        saved = open(path, encoding="utf-8", newline="").read()
        ok("save_scene", ids_in_order(saved) == ids_in_order(text2), "a scene with an unknown component saves back unchanged")
        call("play")
        wait_for(lambda: call("info")["simulation"] == "Playing")
        call("stop")
        wait_for(lambda: call("info")["simulation"] == "Editing")
        ok("stop", len(entity("SmokeMissing").get("missing") or []) == 1, "Play / Stop keeps the missing component")
        # A field the type no longer has is dropped; the scene still opens.
        k = saved.index("translation:", saved.index('"SmokeMissing"'))
        text3 = saved[:k] + "old_field: 3.0,\n          " + saved[k:]
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(text3)
        call("open_scene", {"path": rel})
        ok("open_scene", find_one("SmokeMissing") is not None, "an unknown field doesn't stop the scene from opening")

        types = call("data_asset")["types"]
        ok("data_asset", isinstance(types, list), f"types listed: {types}")
        if not types:
            err = call_err("create_asset", {"type": "NoSuchType", "path": "_smoke_data/x"})
            ok("create_asset", "no data asset type" in err, f"refused without registered types: {err}")
            err = call_err("data_asset", {"path": "_smoke_data/none.asset.ron"})
            ok("data_asset", "none.asset.ron" in err, f"a missing file: {err}")
            return
        t = types[0]
        try:
            r = call("create_asset", {"type": t["name"], "path": "_smoke_data/first"})
            ok("create_asset", r["path"] == "_smoke_data/first.asset.ron"
               and os.path.isfile(os.path.join(assets_dir, "_smoke_data", "first.asset.ron")), f"created: {r['path']}")
            ok("create_asset", "already exists" in call_err("create_asset", {"type": t["name"], "path": "_smoke_data/first"}),
               "an existing file is refused")
            got = call("data_asset", {"path": r["path"]})
            ok("data_asset", got["type"] == t["type_path"] and got["value"] == t["default"], "a new file holds the default")

            def number_path(v):
                # A patch changing the first number field found (nested objects too), and its new value.
                if isinstance(v, dict):
                    for key, x in v.items():
                        if isinstance(x, (int, float)) and not isinstance(x, bool):
                            return {key: x + 1}, x + 1
                        inner = number_path(x)
                        if inner:
                            return {key: inner[0]}, inner[1]
                return None
            def leaf(v, patch):
                # The value at the patch's path.
                while isinstance(patch, dict):
                    key = next(iter(patch))
                    v, patch = v[key], patch[key]
                return v
            found = number_path(got["value"])
            if found:
                patch, want = found
                after = call("data_asset", {"path": r["path"], "value": patch})
                ok("data_asset", abs(leaf(after["value"], patch) - want) < 1e-4, f"the change is saved: {patch}")
                text = open(os.path.join(assets_dir, "_smoke_data", "first.asset.ron"), encoding="utf-8").read()
                ok("data_asset", text.lstrip().startswith("{") and t["type_path"] in text, "the file names its type")
            else:
                ok("data_asset", call("data_asset", {"path": r["path"], "value": {}})["value"] == got["value"], "an empty change")
        finally:
            if os.path.isdir(os.path.join(assets_dir, "_smoke_data")):
                call("delete_asset", {"path": "_smoke_data"})
    step("data_asset", missing_and_data)

    # --- Hitboxes and a ragdoll on the Fox (Unity's Ragdoll Wizard) ------------------------
    def hitboxes():
        settings_path = os.path.join(project_dir, "project.ron")
        original = open(settings_path, encoding="utf-8", newline="").read()
        fox = None
        try:
            fox = call("spawn", {"kind": "model", "path": "models/Fox.glb", "name": "SmokeHitboxFox", "position": [-60, 0, 60], "select": False})["id"]
            picked = ["b_Head_05", "b_Spine01_02", "b_Hip_01", "b_LeftLeg01_015", "b_LeftLeg02_016",
                      {"bone": "b_RightLeg01_019", "name": "leg", "multiplier": 0.5}]
            # The model spawns its skeleton a few frames later: 'still loading' until then.
            end = time.time() + 20.0
            while True:
                try:
                    r = call("create_hitboxes", {"entity": fox, "bones": picked})
                    break
                except RpcError as e:
                    if "loading" not in str(e) or time.time() > end:
                        raise
                    time.sleep(0.25)
            ok("create_hitboxes", r["count"] == 6 and r["humanoid"] is False and r["layer"] == "Hitbox" and r["model"]["id"] == fox,
               f"{ {k: r.get(k) for k in ('count', 'humanoid', 'layer', 'layer_added', 'model')} }")
            by_bone = {h["bone"].split("/")[-1]: h for h in r["hitboxes"]}
            head = by_bone["b_Head_05"]
            ok("create_hitboxes", head["name"] == "head" and head["damage_multiplier"] == 2.0, f"the head: {head}")
            ok("create_hitboxes", by_bone["b_Spine01_02"]["name"] == "torso" and by_bone["b_LeftLeg02_016"]["name"] == "limb",
               f"roles from the bone names: {by_bone}")
            ok("create_hitboxes", by_bone["b_RightLeg01_019"]["name"] == "leg" and by_bone["b_RightLeg01_019"]["damage_multiplier"] == 0.5,
               f"a bone object's name and multiplier: {by_bone['b_RightLeg01_019']}")
            col = comp(entity(head["entity"]["id"]), "Collider3d")
            ok("create_hitboxes", col is not None and "Hitbox" in json.dumps(col) and "Capsule" in json.dumps(col), f"a capsule on the Hitbox layer: {col}")
            ok("create_hitboxes", "Hitbox" in call("project_settings")["settings"]["physics"]["layers"], "the Hitbox layer exists")
            # A ray down onto the head's hitbox reports it, its bone and the Fox.
            at = head["position"]
            hit = call("raycast", {"origin": [at[0], at[1] + 200, at[2]], "max_distance": 400, "layers": ["Hitbox"], "meshes": False})
            hb = hit.get("hitbox") or {}
            ok("raycast", hit["hit"] and hit["entity"]["id"] == head["entity"]["id"] and hb.get("name") == "head"
               and (hb.get("bone_path") or "").endswith("b_Head_05") and hb.get("character", {}).get("id") == fox, f"{hit}")
            miss = call("raycast", {"origin": [at[0], at[1] + 200, at[2]], "max_distance": 400, "layers": ["Hitbox"], "meshes": False, "exclude": [fox]})
            ok("raycast", miss["hit"] is False, f"excluding the Fox passes its hitboxes: {miss}")
            # Again without bones: the bones named like a head, spine, hips, arms and legs, replacing these.
            r = call("create_hitboxes", {"entity": fox})
            names = sorted(h["bone"].split("/")[-1] for h in r["hitboxes"])
            ok("create_hitboxes", r["replaced"] == 6 and r["count"] >= 8 and "b_Head_05" in names and "b_LeftFoot01_017" not in names
               and "b_Tail01_012" not in names, f"{r['replaced']} replaced, {names}")
            # The ragdoll from them.
            rd = call("create_ragdoll", {"entity": fox, "total_mass": 20})
            ok("create_ragdoll", len(rd["parts"]) == r["count"] and abs(sum(x["mass"] for x in rd["parts"]) - 20) < 0.05, f"{rd['parts']}")
            roots = [x for x in rd["parts"] if x["parent"] is None]
            ok("create_ragdoll", len(roots) == 1 and roots[0]["bone"].endswith("b_Hip_01") and roots[0]["joint"]["kind"] == "none", f"{roots}")
            knee = [x for x in rd["parts"] if x["bone"].endswith("b_LeftLeg02_016")]
            ok("create_ragdoll", knee and knee[0]["joint"]["kind"] == "hinge" and knee[0]["parent"].endswith("b_LeftLeg01_015"), f"{knee}")
            st = call("ragdoll", {"entity": fox})
            ok("ragdoll", st["state"] is None and st["playing"] is False and len(st["parts"]) == len(rd["parts"]), f"editing: {st['state']}")
            ok("ragdoll", "only while playing" in call_err("ragdoll", {"entity": fox, "on": True}), "turning it on needs Play")
            # Play: animated until asked, on, off.
            call("play")
            ok("ragdoll", wait_for(lambda: call("info")["simulation"] == "Playing"), "playing")
            ok("ragdoll", wait_for(lambda: call("ragdoll", {"entity": fox})["state"] == "Animated", 5), "a ragdoll starts animated")
            r = call("ragdoll", {"entity": fox, "on": True, "impulse": [0, 0, 40], "point": at})
            ok("ragdoll", r["requested"] == "on", f"{r['requested']}")
            ok("ragdoll", wait_for(lambda: call("ragdoll", {"entity": fox})["state"] == "Ragdoll", 5), "turned on")
            call("ragdoll", {"entity": fox, "on": False})
            ok("ragdoll", wait_for(lambda: call("ragdoll", {"entity": fox})["state"] == "Animated", 5), "turned off")
            call("stop")
            ok("ragdoll", wait_for(lambda: call("info")["simulation"] == "Editing"), "stopped")
        finally:
            if call("info")["simulation"] != "Editing":
                call("stop")
                wait_for(lambda: call("info")["simulation"] == "Editing")
            if find_one("SmokeHitboxFox") is not None:
                call("delete", {"entity": "SmokeHitboxFox"})
            with open(settings_path, "w", encoding="utf-8", newline="") as f:
                f.write(original)
            call("refresh")
    step("create_hitboxes", hitboxes)

    # --- Animator layers, blend trees, avatar masks and events -----------------------------
    def animator_layers_blend():
        import shutil
        d = os.path.join(assets_dir, "_smoke_anim7")
        ctrl, mask = "_smoke_anim7/fox.animator.ron", "_smoke_anim7/head.mask.ron"
        fox = None
        moved_to = None

        def loaded(name, params, timeout=20.0):
            # The controller loads through the asset server the first time it is asked for.
            end = time.time() + timeout
            while True:
                try:
                    return call(name, params)
                except RpcError as e:
                    if "loaded" not in str(e) or time.time() > end:
                        raise
                    time.sleep(0.25)

        try:
            call("select", {"entities": []})
            os.makedirs(d, exist_ok=True)
            shutil.copy(os.path.join(assets_dir, "animators", "fox.animator.ron"), os.path.join(d, "fox.animator.ron"))

            # An Avatar Mask for the Fox: tick the neck (the head under it comes along).
            r = call("avatar_mask", {"path": mask, "create": True, "model": "models/Fox.glb"})
            ok("avatar_mask", r["created"] and r["bones"] == [] and any(n["name"] == "b_Head_05" for n in r["tree"]), f"{ {k: r[k] for k in ('created', 'bones')} }")
            neck = next(n["path"] for n in r["tree"] if n["name"] == "b_Neck_04")
            r = call("avatar_mask", {"path": mask, "tick": [neck]})
            ticked = sorted(n["name"] for n in r["tree"] if n["included"])
            ok("avatar_mask", ticked == ["b_Head_05", "b_Neck_04"] and len(r["bones"]) == 2, f"{ticked} {r['bones']}")
            ok("avatar_mask", "not an Avatar Mask" in call_err("avatar_mask", {"path": "_smoke_anim7/head.ron"}), "a wrong file type is refused")

            # Layers: a Head layer over the base, on the mask.
            r = loaded("animator_layers", {"path": ctrl})
            ok("animator_layers", [l["name"] for l in r["layers"]] == ["Base Layer"], f"{r['layers']}")
            r = call("animator_layers", {"path": ctrl, "action": "add", "name": "Head", "weight": 0.5, "mask": mask})
            ok("animator_layers", r["layer"] == 1 and r["layers"][1]["mask"] == mask and abs(r["layers"][1]["weight"] - 0.5) < 1e-6, f"{r['layers']}")
            ok("animator_layers", "always 1" in call_err("animator_layers", {"path": ctrl, "action": "set", "layer": 0, "weight": 0.2}), "the Base Layer can't change")

            # States in the layer, a blend tree on the base, events, a transition.
            r = call("animator_state", {"path": ctrl, "layer": "Head", "action": "add", "state": "Look", "clip": "models/Fox.glb#Survey"})
            ok("animator_state", r["state"]["name"] == "Look" and r["state"]["default"] and r["states"] == ["Look"], f"{r}")
            tree = {"kind": "1D", "parameter": "Speed", "children": [{"clip": "Walk", "model": "models/Fox.glb"}, {"clip": "models/Fox.glb#Run"}],
                    "automate_thresholds": [0.5, 4.0]}
            r = call("set_state_motion", {"path": ctrl, "state": "Walk", "blend_tree": tree})
            bt = r["motion"]["blend_tree"]
            ok("set_state_motion", bt["kind"] == "Simple1D" and [c["threshold"] for c in bt["children"]] == [0.5, 4.0]
               and bt["children"][0]["clip"] == "models/Fox.glb#Walk", f"{bt}")
            r = call("animator_state", {"path": ctrl, "state": "Walk", "events": [{"time": 0.25, "function": "Footstep", "argument": "left"},
                                                                               {"time": 0.75, "function": "Footstep", "argument": 2}]})
            ev = r["state"]["events"]
            ok("animator_state", r["state"]["motion"] == "blend_tree" and [e["argument_type"] for e in ev] == ["String", "Int"], f"{r['state']}")
            r = call("animator_state", {"path": ctrl, "layer": 1, "action": "add_transition",
                                        "transition": {"from": "AnyState", "to": "Look", "conditions": [{"parameter": "Jump", "test": "IsTrue"}]}})
            ok("animator_state", r["transitions"] == 1 and not any("Look" in p for p in r["problems"]), f"{r}")
            ok("animator_state", "no state 'Nope'" in call_err("animator_state", {"path": ctrl, "state": "Nope", "speed": 2}), "an unknown state")
            r = call("animator_layers", {"path": ctrl, "action": "set", "layer": "Head", "blending": "Additive", "weight": 3})
            ok("animator_layers", r["layers"][1]["blending"] == "Additive" and r["layers"][1]["weight"] == 1.0, f"{r['layers'][1]}")
            call("animator_layers", {"path": ctrl, "action": "set", "layer": "Head", "blending": "Override", "weight": 0.5})
            with open(os.path.join(d, "fox.animator.ron"), encoding="utf-8") as f:
                text = f.read()
            ok("animator_layers", "layers:" in text and "blend_tree:" in text and '"Footstep"' in text and mask in text, "saved in the file")

            # The window: the Head layer's graph, then the Walk blend tree's view.
            call("show_tab", {"tab": "animator"})
            r = call("open_animator", {"path": ctrl, "layer": "Head"})
            ok("open_animator", r["layer"] == 1, f"{r}")
            g = lambda: call("animator_graph", {"path": ctrl})
            ok("animator_graph", wait_for(lambda: g().get("visible") is True and g().get("layer") == 1, 5), "the Head layer is drawn")
            names = [n["name"] for n in g()["nodes"] if n["kind"] == "state"]
            ok("animator_graph", names == ["Look"] and [l["name"] for l in g()["layers"]] == ["Base Layer", "Head"], f"{names}")
            call("open_animator", {"path": ctrl, "layer": 0, "blend_tree": "Walk"})
            ok("animator_graph", wait_for(lambda: (g().get("tree") or {}).get("state") == "Walk", 5), "the blend tree view shows")
            t = g()["tree"]
            ok("animator_graph", len(t["children"]) == 2 and abs(sum(c["weight"] for c in t["children"]) - 1.0) < 1e-3, f"{t}")
            call("open_animator", {"path": ctrl, "blend_tree": ""})

            # It runs: the Fox with this controller, previewed in the editor.
            fox = call("spawn", {"kind": "model", "path": "models/Fox.glb", "name": "SmokeLayeredFox", "position": [70, 0, -70], "select": False})["id"]
            call("add_component", {"entity": fox, "component": "Animator", "value": {"controller": ctrl, "preview": True}})

            def live():
                c = comp(entity(fox), "AnimatorLive")
                return (c or {}).get("value") or {}

            ok("animator_layers", wait_for(lambda: live().get("ready") is True and len(live().get("layers", [])) == 2, 20), f"the layered Animator runs: {live()}")
            lv = live()
            ok("animator_layers", lv["layers"][1]["state"] == "Look" and abs(lv["layers"][1]["weight"] - 0.5) < 1e-6, f"{lv.get('layers')}")

            # Remove the layer again.
            r = call("animator_layers", {"path": ctrl, "action": "remove", "layer": "Head"})
            ok("animator_layers", [l["name"] for l in r["layers"]] == ["Base Layer"], f"{r['layers']}")
        finally:
            if fox is not None:
                call("delete", {"entity": fox})
            call("open_animator", {"path": "animators/fox.animator.ron"})
            call("show_tab", {"tab": "scene"})
            if os.path.isdir(d):
                r = call("delete_asset", {"path": "_smoke_anim7"})
                moved_to = r["moved_to"]
            if moved_to and os.sep + ".editor" + os.sep + "deleted" + os.sep in moved_to:
                discard(os.path.dirname(moved_to))
    step("animator_layers", animator_layers_blend)

    # --- Animator follow-ups: moves keep clip references, root motion, layers from scripts --
    def animator_followups():
        import shutil
        d = os.path.join(assets_dir, "_smoke_anim8")
        ctrl = "_smoke_anim8/walker.animator.ron"
        fox = None
        moved_to = None

        def retry(name, params, timeout=20.0):
            # Models and controllers load through the asset server the first time they are asked for.
            end = time.time() + timeout
            while True:
                try:
                    return call(name, params)
                except RpcError as e:
                    if ("loading" not in str(e) and "loaded" not in str(e)) or time.time() > end:
                        raise
                    time.sleep(0.25)

        def controller_text():
            with open(os.path.join(assets_dir, ctrl), encoding="utf-8") as f:
                return f.read()

        try:
            call("select", {"entities": []})
            os.makedirs(os.path.join(d, "models"), exist_ok=True)
            shutil.copy(os.path.join(assets_dir, "models", "Fox.glb"), os.path.join(d, "models", "fox.glb"))
            m = "_smoke_anim8/models/fox.glb"
            # A controller naming the copy in a state, a nested blend tree and a layer, with a mask.
            with open(os.path.join(d, "head.mask.ron"), "w", encoding="utf-8") as f:
                f.write('(model: "%s", bones: [])\n' % m)
            text = ('(parameters: [(name: "Speed", default: Float(0.0))], states: ['
                    '(name: "Walk", clip: "%(m)s#Walk"), '
                    '(name: "Move", blend_tree: Some((parameter: "Speed", children: [(motion: Clip("%(m)s#Survey")), '
                    '(motion: Tree((parameter: "Speed", children: [(motion: Clip("%(m)s#Walk")), (motion: Clip("%(m)s#Run"), threshold: 1.0)])), threshold: 1.0)])))], '
                    'default_state: "Walk", layers: [(name: "Head", mask: "_smoke_anim8/head.mask.ron", '
                    'states: [(name: "Look", clip: "%(m)s#Survey"), (name: "Still", clip: "%(m)s#Walk")], default_state: "Still")])\n') % {"m": m}
            with open(os.path.join(assets_dir, ctrl), "w", encoding="utf-8") as f:
                f.write(text)
            retry("animator_layers", {"path": ctrl})

            # Renaming the model rewrites every "model#clip" (state, nested tree, layer).
            r = call("move_asset", {"from": m, "to": "_smoke_anim8/models/fox_renamed.glb"})
            ok("move_asset", ctrl in r["rewritten"], f"{r}")
            t = controller_text()
            ok("move_asset", t.count("_smoke_anim8/models/fox_renamed.glb#") == 6 and "models/fox.glb#" not in t, t[:400])
            r = retry("animator_layers", {"path": ctrl})
            ok("move_asset", r["layers"][0]["states"][0]["clip"] == "_smoke_anim8/models/fox_renamed.glb#Walk", "the loaded controller follows at once")
            # A moved mask: the layer follows. A moved folder: everything in it.
            call("move_asset", {"from": "_smoke_anim8/head.mask.ron", "to": "_smoke_anim8/upper.mask.ron"})
            ok("move_asset", '"_smoke_anim8/upper.mask.ron"' in controller_text(), "the layer's mask follows")
            call("move_asset", {"from": "_smoke_anim8/models", "to": "_smoke_anim8/art"})
            t = controller_text()
            ok("move_asset", t.count("_smoke_anim8/art/fox_renamed.glb#") == 6, t[:400])
            m = "_smoke_anim8/art/fox_renamed.glb"
            ok("asset_uses", ctrl in call("asset_uses", {"path": m})["used_by"], "a controller using a model's clips uses the model")

            # Root motion info, like the clip Inspector's.
            r = retry("root_motion", {"model": m})
            names = [c["clip"] for c in r["clips"]]
            ok("root_motion", r["bone"] != "" and {"Survey", "Walk", "Run"} <= set(names), f"{r['bone']} {names}")
            walk = next(c for c in r["clips"] if c["clip"] == "Walk")
            run = next(c for c in r["clips"] if c["clip"] == "Run")
            ok("root_motion", walk["duration"] > 0 and isinstance(walk["loop"]["rotation_matches"], bool), f"{walk}")
            ok("root_motion", "no clip 'Nope'" in call_err("root_motion", {"model": m, "clip": "Nope"}), "an unknown clip")

            # Compute Thresholds on the nested tree: Walk's and Run's speeds.
            r = retry("compute_thresholds", {"path": ctrl, "state": "Move", "tree": [1], "by": "speed"})
            th = [c["threshold"] for c in r["blend_tree"]["children"]]
            ok("compute_thresholds", r["changed"] == 2 and abs(th[0] - round(walk["speed"], 3)) < 2e-3 and abs(th[1] - round(run["speed"], 3)) < 2e-3,
               f"{th} vs {walk['speed']} {run['speed']}")
            ok("compute_thresholds", "plays a clip" in call_err("compute_thresholds", {"path": ctrl, "state": "Walk"}), "a clip state has no tree")

            # Bake Into Pose options on a state.
            r = call("animator_state", {"path": ctrl, "state": "Walk", "root_motion": {"bake_position_y": True}})
            ok("animator_state", r["state"]["root_motion"] == {"bake_rotation": False, "bake_position_y": True, "bake_position_xz": False}, f"{r['state']}")

            # Playing with Apply Root Motion: the Fox moves by its clip's root motion; anim_play reaches a layer.
            fox = call("spawn", {"kind": "model", "path": m, "name": "SmokeRootFox", "position": [80, 0, -80], "select": False})["id"]
            call("add_component", {"entity": fox, "component": "Animator", "value": {"controller": ctrl, "root_motion": "Apply"}})
            start = entity(fox)["transform"]["position"]
            call("play")
            ok("animator_live", wait_for(lambda: call("animator_live", {"entity": fox})["ready"], 20), "it runs")
            lv = call("animator_live", {"entity": fox})
            ok("animator_live", [l["name"] for l in lv["layers"]] == ["Base Layer", "Head"] and lv["layers"][0]["state"] == "Walk", f"{lv['layers']}")
            ok("animator_live", lv["root_motion"]["bone"] != "" or lv["root_motion"]["problem"] != "", f"{lv['root_motion']}")
            # A Walk that goes somewhere takes the object along (one that walks in place may still sway it).
            moves = abs(walk["speed"]) > 0.01
            moved = wait_for(lambda: not close(entity(fox)["transform"]["position"], start, 1e-3), 3)
            ok("animator_live", moved or not moves, f"moved {moved}, the Walk clip's speed {walk['speed']}")
            r = call("anim_play", {"entity": fox, "state": "Look", "layer": "Head", "fade": 0.1})
            ok("anim_play", r["layer"] == 1, f"{r}")
            ok("anim_play", wait_for(lambda: call("animator_live", {"entity": fox})["layers"][1]["state"] == "Look", 5), "the Head layer plays Look")
            ok("anim_play", "no state 'Nope'" in call_err("anim_play", {"entity": fox, "state": "Nope", "layer": 1}), "an unknown state")
            ok("anim_play", "no layer" in call_err("anim_play", {"entity": fox, "state": "Look", "layer": "Arms"}), "an unknown layer")
            r = call("animator_live", {"entity": fox, "set": {"Speed": 0.5}})
            ok("animator_live", r["set"] == ["Speed"], f"{r['set']}")
            ok("animator_live", wait_for(lambda: next(p["value"] for p in call("animator_live", {"entity": fox})["parameters"] if p["name"] == "Speed") == 0.5, 3),
               "a parameter set while playing")
            call("stop")
            ok("animator_live", wait_for(lambda: call("info")["simulation"] == "Editing"), "stopped")
            ok("animator_live", close(entity(fox)["transform"]["position"], start), "Stop puts it back")
        finally:
            if call("info")["simulation"] != "Editing":
                call("stop")
                wait_for(lambda: call("info")["simulation"] == "Editing")
            if fox is not None:
                call("delete", {"entity": fox})
            if os.path.isdir(d):
                r = call("delete_asset", {"path": "_smoke_anim8"})
                moved_to = r["moved_to"]
            if moved_to and os.sep + ".editor" + os.sep + "deleted" + os.sep in moved_to:
                discard(os.path.dirname(moved_to))
    step("move_asset", animator_followups)

    # --- ProBuilder, part 2: more operations, selection commands, vertex colours, UVs, Poly Shape ----
    def promesh_more():
        made = []

        def cube(name, x):
            r = call("promesh_create", {"shape": "cube", "name": name, "position": [x, 0.5, 44], "select": False})
            made.append(r["id"])
            info = call("promesh_info", {"entity": r["id"]})
            along = lambda axis, sign: [f for f in info["face_list"] if f["normal"][axis] * sign > 0.99][0]
            return r["id"], info, along

        try:
            # Bevel the top's outline: four strips, still closed; Grow / Select Ring leave the mesh alone.
            a, info, along = cube("SmokePB2Bevel", 30)
            top = along(1, 1)
            b = call("promesh_edit", {"entity": a, "op": "bevel", "faces": [top["index"]], "amount": 0.1})
            ok("promesh_edit", b["faces"] == 10 and b["closed"] and len(b["selected"]["faces"]) == 4, f"bevel: {b}")
            g = call("promesh_edit", {"entity": a, "op": "grow", "faces": [top["index"]]})
            ok("promesh_edit", len(g["selected"]["faces"]) == 5 and g["faces"] == 10, f"grow: {g}")
            # Insert Edge Loop and Select Ring across the side band of a fresh cube.
            c, info, along = cube("SmokePB2Loop", 32)
            v = along(1, 1)["vertices"]
            ring = call("promesh_edit", {"entity": c, "op": "select_ring", "edges": [[v[0], v[1]]]})
            ok("promesh_edit", len(ring["selected"]["edges"]) == 4, f"select_ring: {ring['selected']}")
            lc = call("promesh_edit", {"entity": c, "op": "insert_edge_loop", "edges": [[v[0], v[1]]], "amount": 0.25})
            ok("promesh_edit", lc["faces"] == 10 and lc["vertices"] == 12 and lc["closed"] and len(lc["selected"]["edges"]) == 4, f"loop cut: {lc}")
            # Pivot to the -X face, then Mirror X welded: a closed 2 x 1 x 1 box.
            m, info, along = cube("SmokePB2Mirror", 34)
            left = along(0, -1)
            call("promesh_edit", {"entity": m, "op": "set_pivot", "faces": [left["index"]]})
            mi = call("promesh_info", {"entity": m, "face_list": False})
            ok("promesh_edit", abs(mi["bounds"]["min"][0]) < 1e-3, f"set_pivot: {mi['bounds']}")
            mr = call("promesh_edit", {"entity": m, "op": "mirror", "axis": "x", "weld": True})
            mi = call("promesh_info", {"entity": m, "face_list": False})
            ok("promesh_edit", mr["faces"] == 10 and mi["closed"] and abs(mi["volume"] - 2.0) < 1e-3, f"mirror: {mr} {mi.get('volume')}")
            # Delete the top: Select Hole finds it, Bridge two of its sides closes it; vertex colours on and off.
            h, info, along = cube("SmokePB2Hole", 36)
            t = along(1, 1)
            corners = t["vertices"]
            d = call("promesh_edit", {"entity": h, "op": "delete", "faces": [t["index"]]})
            ok("promesh_edit", not d["closed"], f"delete: {d}")
            hole = call("promesh_edit", {"entity": h, "op": "select_hole"})
            ok("promesh_edit", len(hole["selected"]["edges"]) == 4, f"select_hole: {hole['selected']}")
            br = call("promesh_edit", {"entity": h, "op": "bridge", "edges": [[corners[0], corners[1]], [corners[2], corners[3]]]})
            ok("promesh_edit", br["faces"] == 6 and br["closed"], f"bridge: {br}")
            col = call("promesh_edit", {"entity": h, "op": "set_color", "faces": [0, 1], "color": [1, 0, 0]})
            hi = call("promesh_info", {"entity": h})
            ok("promesh_edit", hi["vertex_colors"] and hi["face_list"][0]["colors"] and col["selected"]["faces"] == [0, 1], "set_color")
            call("promesh_edit", {"entity": h, "op": "clear_color", "faces": [0, 1]})
            ok("promesh_edit", not call("promesh_info", {"entity": h})["vertex_colors"], "clear_color")
            ok("promesh_edit", "unknown op" in call_err("promesh_edit", {"entity": h, "op": "explode"}), "bad op error")

            # UVs: all automatic; Fit puts the top in 0..1; a move makes it manual; Reset makes it automatic again.
            u = call("promesh_uv", {"entity": a})
            ok("promesh_uv", len(u["faces"]) == 10 and all(f["mode"] == "auto" for f in u["faces"]), f"info: {len(u['faces'])}")
            fit = call("promesh_uv", {"entity": a, "faces": [top["index"]], "op": "auto", "fill": "fit", "rotation": 30})
            uvs = fit["faces"][0]["uvs"]
            ok("promesh_uv", fit["faces"][0]["auto"]["fill"] == "fit" and all(-1e-3 <= x <= 1 + 1e-3 for p in uvs for x in p), f"fit: {uvs}")
            mv = call("promesh_uv", {"entity": a, "faces": [top["index"]], "op": "move", "offset": [0.5, 0]})
            ok("promesh_uv", mv["faces"][0]["mode"] == "manual" and abs(mv["bounds"]["min"][0] - fit["bounds"]["min"][0] - 0.5) < 1e-3, f"move: {mv['bounds']}")
            call("undo")
            ok("promesh_uv", call("promesh_uv", {"entity": a, "faces": [top["index"]]})["faces"][0]["mode"] == "auto", "a UV change is one undo step")
            rs = call("promesh_uv", {"entity": a, "faces": [top["index"]], "op": "reset"})
            ok("promesh_uv", rs["faces"][0]["auto"]["fill"] == "tile", f"reset: {rs['faces'][0]['auto']}")
            ok("promesh_uv", "unknown fill" in call_err("promesh_uv", {"entity": a, "op": "auto", "fill": "wrap"}), "bad fill error")

            # Poly Shape: an L outline on the ground, 2 high; then 3 high; the Scene view tool on and off.
            ps = call("promesh_polyshape", {"name": "SmokePoly", "height": 2,
                                            "points": [[40, 0, 40], [42, 0, 40], [42, 0, 41], [41, 0, 41], [41, 0, 42], [40, 0, 42]]})
            made.append(ps["id"])
            ok("promesh_polyshape", ps["faces"] == 8 and ps["closed"] and ps["height"] == 2 and len(ps["points"]) == 6, f"{ps}")
            pi = call("promesh_info", {"entity": ps["id"], "face_list": False})
            ok("promesh_polyshape", abs(pi["volume"] - 6.0) < 1e-3 and pi["shape"]["shape"] == "poly_shape", f"{pi.get('volume')} {pi.get('shape')}")
            ps2 = call("promesh_polyshape", {"entity": ps["id"], "height": 3})
            ok("promesh_polyshape", abs(call("promesh_info", {"entity": ps["id"], "face_list": False})["volume"] - 9.0) < 1e-3 and ps2["height"] == 3, f"{ps2}")
            ok("promesh_polyshape", "at least three" in call_err("promesh_polyshape", {"points": [[0, 0], [1, 0]]}), "too few points")
            call("show_tab", {"tab": "scene"})
            ok("promesh_polyshape", call("promesh_polyshape", {"draw": True})["tool"] == "drawing", "the tool starts")
            ok("promesh_polyshape", call("promesh_polyshape", {"draw": False})["tool"] == "off", "the tool ends")
        finally:
            call("promesh_polyshape", {"draw": False})
            for e in made:
                try:
                    call("delete", {"entity": e})
                except RpcError:
                    pass
    step("promesh_polyshape", promesh_more)

    # --- Shader Graph: a fresnel rim with a time pulse in Emission, on a cube ---------------
    def shader_graph():
        rel = "shaders/_smoke/smoke_graph.shadergraph.ron"
        path = os.path.join(assets_dir, "shaders", "_smoke", "smoke_graph.shadergraph.ron")
        cube = None
        if os.path.exists(path):
            discard(path)
        try:
            lib = call("shadergraph_nodes")
            kinds = {n["kind"] for n in lib["nodes"]}
            ok("shadergraph_nodes", len(kinds) >= 40 and {"FresnelEffect", "Time", "SampleTexture2D", "Voronoi", "Output"} <= kinds, f"{len(kinds)} kinds")
            fres = call("shadergraph_nodes", {"kind": "fresnel effect"})["nodes"]
            ok("shadergraph_nodes", len(fres) == 1 and [p["id"] for p in fres[0]["inputs"]] == ["Normal", "ViewDir", "Power"], f"{fres}")

            r = call("shadergraph_create", {"path": "shaders/_smoke/smoke_graph", "template": "lit"})
            ok("shadergraph_create", r["path"] == rel and os.path.exists(path), f"{r.get('path')}")
            ok("shadergraph_create", r["properties"][0]["reference"] == "_BaseColor" and r["output_connections"]["BaseColor"]["node"] == "n1",
               f"lit template: {r['properties']} {r['output_connections']}")
            ok("shadergraph_create", "exists" in call_err("shadergraph_create", {"path": rel}), "an existing file is not overwritten")

            ops = [
                {"op": "add_property", "name": "Rim Color", "type": "Color", "default": "#33e6ff"},          # 0
                {"op": "add_property", "name": "Pulse Speed", "type": "Range", "min": 0, "max": 10, "default": 3},  # 1
                {"op": "add_node", "kind": "FresnelEffect", "id": "fresnel", "values": {"Power": 3}},         # 2
                {"op": "add_node", "kind": "Property", "property": "_RimColor"},                             # 3
                {"op": "add_node", "kind": "Multiply"},                                                      # 4
                {"op": "connect", "from": "fresnel", "to": "$4", "to_port": "A"},
                {"op": "connect", "from": "$3", "to": "$4", "to_port": "B"},
                {"op": "add_node", "kind": "Time"},                                                          # 7
                {"op": "add_node", "kind": "Property", "property": "_PulseSpeed"},                           # 8
                {"op": "add_node", "kind": "Multiply"},                                                      # 9
                {"op": "connect", "from": "$7", "from_port": "Time", "to": "$9", "to_port": "A"},
                {"op": "connect", "from": "$8", "to": "$9", "to_port": "B"},
                {"op": "add_node", "kind": "Sine"},                                                          # 12
                {"op": "connect", "from": "$9", "to": "$12", "to_port": "In"},
                {"op": "add_node", "kind": "Remap", "values": {"OutMinMax": [0.4, 1.0]}},                   # 14
                {"op": "connect", "from": "$12", "to": "$14", "to_port": "In"},
                {"op": "add_node", "kind": "Multiply"},                                                      # 16
                {"op": "connect", "from": "$4", "to": "$16", "to_port": "A"},
                {"op": "connect", "from": "$14", "to": "$16", "to_port": "B"},
                {"op": "connect", "from": "$16", "to": "output", "to_port": "emission"},
                {"op": "set_settings", "surface": "transparent"},
                {"op": "set_value", "node": "output", "port": "Alpha", "value": 0.8},
            ]
            r = call("shadergraph_edit", {"path": rel, "ops": ops})
            created = r["created"]
            ok("shadergraph_edit", r["saved"] and not r["unsaved"] and r["error"] is None, f"saved, no error: {r.get('error')}")
            ok("shadergraph_edit", created[0] == "_RimColor" and created[2] == "fresnel" and r["output_connections"]["Emission"]["node"] == created[16],
               f"created {created}, outputs {r['output_connections']}")
            slots = {p["reference"]: p["slot"] for p in r["properties"]}
            ok("shadergraph_edit", slots == {"_BaseColor": "color", "_RimColor": "secondary_color", "_PulseSpeed": "params.x"}, f"slots {slots}")
            ok("shadergraph_edit", "op 0" in call_err("shadergraph_edit", {"path": rel, "ops": [{"op": "add_node", "kind": "Nope"}]}), "a bad op names it")
            ok("shadergraph_edit", "loop" in call_err("shadergraph_edit", {"path": rel, "ops": [
                {"op": "connect", "from": created[16], "to": created[4], "to_port": "A"}]}), "no loops")
            with open(path, encoding="utf-8") as f:
                text = f.read()
            ok("shadergraph_edit", "FresnelEffect" in text and "_RimColor" in text and "Transparent" in text, "written to the file")

            info = call("shadergraph_info", {"path": rel})
            wgsl = info["wgsl"] or ""
            ok("shadergraph_info", "fn graph_surface(i: GraphInputs) -> GraphOutputs" in wgsl and "// Fresnel Effect (fresnel)" in wgsl
               and "// shader_graph: transparent lit one_sided" in wgsl and "material.params.x" in wgsl, wgsl[:400])
            ok("shadergraph_info", len(info["nodes"]) == 11 and info["settings"]["surface"] == "transparent" and not info["unsaved"],
               f"{len(info['nodes'])} nodes, {info['settings']}")

            # On a cube (ShaderMaterial), where the camera looks so Bevy compiles it.
            call("show_tab", {"tab": "scene"})
            since = call("logs", {"limit": 1})["next_seq"]
            pivot = call("info")["editor_camera"]["pivot"]
            cube = call("spawn", {"kind": "cube", "name": "SmokeGraphCube", "position": pivot})["id"]
            call("add_component", {"entity": cube, "component": "ShaderMaterial", "value": {"shader": rel}})
            ok("shadergraph_info", comp(entity(cube), "ShaderMaterial")["value"]["shader"] == rel, "the cube uses the graph")
            time.sleep(2.0)
            bad = [e["message"][:200] for e in call("logs", {"since": since})["entries"]
                   if e["level"] in ("ERROR", "WARN") and ("smoke_graph" in e["message"] or "shader" in e["message"].lower())]
            ok("shadergraph_info", not bad, f"no shader errors in the log: {bad}")
            ok("shadergraph_info", all(e["path"] != rel for e in call("code_errors")["errors"]), "no compile error listed")
            ok("shadergraph_info", call("shadergraph_info", {"path": rel, "wgsl": False})["compile_error"] is None, "no compile error on the graph")

            # The window shows it (its rects come from the next frame).
            call("shadergraph_info", {"path": rel, "open": True, "wgsl": False})
            ok("shadergraph_info", wait_for(lambda: "window" in call("shadergraph_info", {"path": rel, "wgsl": False}), 5), "the Shader Graph window draws it")

            # Deleted and made again under the same name: the new graph, not the one that was open.
            had = len(call("shadergraph_info", {"path": rel, "wgsl": False})["nodes"])
            call("delete", {"entity": cube})
            cube = None
            call("delete_asset", {"path": rel})
            again = call("shadergraph_create", {"path": rel, "template": "lit"})
            ok("shadergraph_create", had > 2 and [n["id"] for n in again["nodes"]] == ["n1", "output"],
               f"a graph made where a deleted one was is a new graph: {had} nodes before, now {[n['id'] for n in again['nodes']]}")
        finally:
            if cube is not None:
                try:
                    call("delete", {"entity": cube})
                except RpcError:
                    pass
            call("show_tab", {"tab": "scene"})
            if os.path.exists(path):
                discard(path)
    step("shadergraph_edit", shader_graph)

    # --- Particle systems: a burst, colour over lifetime and plane collision; preview, then play ---------
    def particle_systems():
        names = ["SmokeParticles", "SmokeParticleFloor"]
        try:
            call("spawn", {"kind": "empty", "name": "SmokeParticleFloor", "position": [60, -1, 60], "select": False})
            fx = call("spawn", {"kind": "particle_system", "name": "SmokeParticles", "position": [60, 0, 60], "select": False})["id"]
            value = {
                "main": {"duration": 1.0, "start_lifetime": {"Constant": 2.0}, "gravity_modifier": {"Constant": 1.0}},
                "emission": {"rate_over_time": {"Constant": 0.0},
                             "bursts": [{"time": 0.0, "count": {"Constant": 40.0}, "cycles": 0, "interval": 0.5, "probability": 1.0}]},
                "color_over_lifetime": {"enabled": True},
                "collision": {"enabled": True, "mode": "Planes", "planes": [{"object": "SmokeParticleFloor"}],
                              "bounce": {"Constant": 0.5}, "send_collision_messages": True},
            }
            call("set_component", {"entity": fx, "component": "ParticleSystem", "value": value})
            info = call("particles_info", {"entity": fx})
            ok("particles_info", info["modules"]["collision"] and info["modules"]["color_over_lifetime"] and info["modules"]["emission"],
               f"modules: {info['modules']}")
            dirty = call("info")["unsaved_changes"]
            # Edit mode: play is the Scene view preview.
            r = call("particles", {"entity": fx, "action": "play"})
            ok("particles", r["simulating"] and r["state"] == "playing", f"play: {r}")
            ok("particles_info", wait_for(lambda: call("particles_info", {"id": fx})["alive"] > 0, 5), "particles while previewing")
            r = call("particles", {"entity": fx, "action": "emit", "count": 7})
            ok("particles", r["alive"] >= 7, f"emit: {r['alive']}")
            ok("particles", call("info")["unsaved_changes"] == dirty, "previewing doesn't change the scene")
            r = call("particles", {"entity": fx, "action": "stop"})
            ok("particles", r["state"] == "stopped" and r["alive"] == 0, f"stop clears: {r}")
            ok("particles", "unknown action" in call_err("particles", {"entity": fx, "action": "explode"}), "a bad action is refused")
            ok("particles", "no ParticleSystem" in call_err("particles", {"entity": "SmokeParticleFloor", "action": "play"}), "not a system")
            # Play mode: it plays on awake; pause and stop it there.
            call("play")
            ok("particles_info", wait_for(lambda: call("info")["simulation"] == "Playing"), "state Playing")
            ok("particles_info", wait_for(lambda: call("particles_info", {"entity": "SmokeParticles"})["alive"] > 0, 5), "it plays on awake")
            r = call("particles", {"entity": "SmokeParticles", "action": "pause"})
            ok("particles", r["state"] == "paused", f"pause: {r['state']}")
            r = call("particles", {"entity": "SmokeParticles", "action": "stop"})
            ok("particles", r["state"] == "stopped" and r["alive"] == 0, f"stop: {r['state']} {r['alive']}")
        finally:
            if call("info")["simulation"] != "Editing":
                call("stop")
                wait_for(lambda: call("info")["simulation"] == "Editing")
            for n in names:
                try:
                    call("delete", {"entity": n})
                except RpcError:
                    pass
    step("particles", particle_systems)

    # --- Particle System part 3: trails, Birth sub emitters, lights, mesh particles, force fields --------------
    def particle_modules():
        names = ["SmokeFirework", "SmokeTorch", "SmokeDebris", "SmokeBlown", "SmokeWindField"]
        try:
            # The Firework: rockets with trails; a Birth sub emitter sparkles along them.
            fw = call("spawn", {"kind": "particle_firework", "name": "SmokeFirework", "position": [70, 0, 60], "select": False})["id"]
            r = call("particles", {"entity": fw, "action": "restart"})
            ok("particles", len(r["children"]) == 2, f"the Firework's two child systems: {r['children']}")
            ok("particles_info", wait_for(lambda: call("particles_info", {"entity": fw})["trail_vertices"] > 0, 5), "rocket trails")
            ok("particles_info", wait_for(lambda: call("particles_info", {"entity": fw})["children"][0]["alive"] > 0, 5),
               "the Birth sub emitter sparkles along the rockets")
            # The Torch: a few pooled point lights, never more than its Maximum Lights (3).
            torch = call("spawn", {"kind": "particle_torch", "name": "SmokeTorch", "position": [72, 0, 60], "select": False})["id"]
            call("particles", {"entity": torch, "action": "play"})
            ok("particles_info", wait_for(lambda: 0 < call("particles_info", {"entity": torch})["lights"] <= 3, 5), "the Torch's lights")
            # Debris: mesh particles (lit cubes, 24 vertices each).
            deb = call("spawn", {"kind": "particle_debris", "name": "SmokeDebris", "position": [74, 0, 60], "select": False})["id"]
            call("particles", {"entity": deb, "action": "restart"})

            def cubes():
                i = call("particles_info", {"entity": deb})
                return i["render_mode"] == "Mesh" and i["mesh_ready"] and i["vertices"] > 0 and i["vertices"] % 24 == 0
            ok("particles_info", wait_for(cubes, 5), "mesh particles: a cube per particle")
            # External Forces and a Particle System Force Field.
            blown = call("spawn", {"kind": "particle_system", "name": "SmokeBlown", "position": [76, 0, 60], "select": False,
                                   "components": {"ParticleSystem": {"external_forces": {"enabled": True}}}})["id"]
            call("spawn", {"kind": "particle_force_field", "name": "SmokeWindField", "position": [76, 0, 60], "select": False,
                           "components": {"ParticleSystemForceField": {"direction": {"x": {"Constant": 5.0}}}}})
            call("particles", {"entity": blown, "action": "play"})
            ok("particles_info", wait_for(lambda: call("particles_info", {"entity": blown})["force_fields"] == 1, 5), "the field acts on it")
            call("set_component", {"entity": blown, "component": "ParticleSystem",
                                   "value": {"external_forces": {"influence_filter": "List", "influence_list": [{"object": "SomeOtherField"}]}}})
            ok("particles_info", wait_for(lambda: call("particles_info", {"entity": blown})["force_fields"] == 0, 5),
               "the Influence Filter's list leaves it out")
        finally:
            for n in names:
                try:
                    call("delete", {"entity": n})
                except RpcError:
                    pass
    step("particle_modules", particle_modules)

    # --- Shader Graph part 2: 3 textures + 12 numbers (property block), alpha clip shadows,
    #     copy / paste between graphs, properties by name, node previews ---------------------------
    def shader_graph_more():
        rel = "shaders/_smoke/smoke_graph_big.shadergraph.ron"
        rel2 = "shaders/_smoke/smoke_graph_paste.shadergraph.ron"
        paths = [os.path.join(assets_dir, *r.split("/")) for r in (rel, rel2)]
        cube = None
        for p in paths:
            if os.path.exists(p):
                discard(p)
        try:
            call("shadergraph_create", {"path": rel, "template": "unlit"})
            ops = [{"op": "add_property", "name": f"F{k}", "type": "Float", "default": k} for k in range(12)]   # 0..11
            ops += [{"op": "add_property", "name": f"Tex{k}", "type": "Texture2D", "texture": "textures/checker.png"} for k in range(3)]  # 12..14
            ops += [
                {"op": "add_node", "kind": "Property", "property": "_Tex2"},       # 15
                {"op": "add_node", "kind": "SampleTexture2D"},                     # 16
                {"op": "connect", "from": "$15", "to": "$16", "to_port": "Texture"},
                {"op": "connect", "from": "$16", "from_port": "RGBA", "to": "output", "to_port": "BaseColor"},
                {"op": "connect", "from": "$16", "from_port": "A", "to": "output", "to_port": "Alpha"},
                {"op": "add_node", "kind": "Property", "property": "_F11"},        # 20
                {"op": "connect", "from": "$20", "to": "output", "to_port": "AlphaClipThreshold"},
                {"op": "set_settings", "alpha_clip": True},
            ]
            r = call("shadergraph_edit", {"path": rel, "ops": ops, "wgsl": True})
            tex_prop, sampler = r["created"][15], r["created"][16]
            ok("shadergraph_edit", r["error"] is None, f"3 textures + 12 floats generate: {r.get('error')}")
            slots = {p["reference"]: p["slot"] for p in r["properties"]}
            ok("shadergraph_edit", slots["_F8"] == "property_block[0].x" and slots["_F11"] == "property_block[0].w"
               and slots["_Tex2"] == "texture_3", f"slots {slots}")
            info = call("shadergraph_info", {"path": rel})
            ok("shadergraph_info", "fn graph_clip(" in (info["wgsl"] or "") and "alpha_clip" in (info["wgsl"] or "")
               and "editor::shader_material_prepass" in (info["prepass_wgsl"] or ""), "alpha clip: graph_clip and the #prepass shader")
            ok("shadergraph_info", "sg_sample_texture_3(" in (info["wgsl"] or ""), "the third texture's sampler")

            # On a cube: properties by name (block, texture slot), through set_component too.
            call("show_tab", {"tab": "scene"})
            since = call("logs", {"limit": 1})["next_seq"]
            pivot = call("info")["editor_camera"]["pivot"]
            cube = call("spawn", {"kind": "cube", "name": "SmokeGraphBig", "position": pivot})["id"]
            call("add_component", {"entity": cube, "component": "ShaderMaterial",
                                   "value": {"shader": rel, "properties": {"F9": 0.25}}})
            props = call("shadergraph_properties", {"entity": cube})["properties"]
            ok("shadergraph_properties", props["_F9"]["value"] == 0.25 and props["_F10"]["value"] == 10
               and props["_Tex0"]["value"] == "textures/checker.png", f"defaults + by name on add: {props.get('_F9')}, {props.get('_F10')}")
            r = call("shadergraph_properties", {"entity": cube, "values": {"_F8": 4.5, "Tex1": "textures/bricks.png"}})
            ok("shadergraph_properties", sorted(r["set"]) == ["_F8", "_Tex1"] and r["properties"]["_F8"]["value"] == 4.5, f"{r['set']}")
            value = comp(entity(cube), "ShaderMaterial")["value"]
            ok("shadergraph_properties", value["texture_2"] == "textures/bricks.png" and value["property_block"][0][0] == 4.5,
               f"stored in texture_2 / property_block: {value.get('texture_2')}, {value.get('property_block')}")
            ok("shadergraph_properties", "no property" in call_err("shadergraph_properties", {"entity": cube, "values": {"Nope": 1}}), "unknown name refused")
            call("set_component", {"entity": cube, "component": "ShaderMaterial", "value": {"properties": {"_F0": 7}}})
            ok("shadergraph_properties", call("shadergraph_properties", {"entity": cube})["properties"]["_F0"]["value"] == 7, "set_component value.properties")
            time.sleep(2.0)
            bad = [e["message"][:200] for e in call("logs", {"since": since})["entries"]
                   if e["level"] in ("ERROR", "WARN") and ("smoke_graph_big" in e["message"] or "shader" in e["message"].lower())]
            ok("shadergraph_edit", not bad, f"no shader errors in the log (main pass and the clip prepass): {bad}")

            # Copy in one graph, paste in another: the properties come along.
            call("shadergraph_create", {"path": rel2, "template": "lit"})
            r = call("shadergraph_edit", {"path": rel, "ops": [{"op": "copy", "ids": [tex_prop, sampler]}], "save": False})
            text = r["clipboard"]
            ok("shadergraph_edit", text.startswith("// Shader Graph nodes") and "_Tex2" in text, text[:120])
            r = call("shadergraph_edit", {"path": rel2, "ops": [{"op": "paste", "text": text, "at": [-600, 0]}]})
            pasted = r["created_all"][0]
            refs = [p["reference"] for p in r["properties"]]
            ok("shadergraph_edit", len(pasted) == 2 and "_Tex2" in refs and r["error"] is None, f"pasted {pasted}, properties {refs}")
            ok("shadergraph_edit", any(e["from"] in pasted and e["to"] in pasted for e in r["edges"]), "the inner wire is kept")
            ok("shadergraph_edit", "no Shader Graph nodes" in call_err("shadergraph_edit", {"path": rel2, "ops": [{"op": "paste", "text": "hello"}]}),
               "other text is refused")

            # Node previews in the window.
            call("shadergraph_info", {"path": rel, "open": True, "wgsl": False})
            wait_for(lambda: "window" in call("shadergraph_info", {"path": rel, "wgsl": False}), 5)
            r = call("shadergraph_preview", {"path": rel, "node": sampler, "on": True})
            ok("shadergraph_preview", [p["node"] for p in r["previews"]] == [sampler] and r["previews"][0]["error"] is None, f"{r['previews']}")
            ok("shadergraph_preview", wait_for(lambda: any("preview" in n for n in call("shadergraph_info", {"path": rel, "wgsl": False})["window"]["nodes"]), 5),
               "the canvas draws it under the node")
            r = call("shadergraph_preview", {"path": rel, "node": sampler, "on": False})
            ok("shadergraph_preview", r["previews"] == [], "hidden again")
            ok("shadergraph_preview", "doesn't show" in call_err("shadergraph_preview", {"path": rel2, "node": "n1", "on": True}), "only the shown graph")
        finally:
            if cube is not None:
                try:
                    call("delete", {"entity": cube})
                except RpcError:
                    pass
            call("show_tab", {"tab": "scene"})
            for p in paths:
                if os.path.exists(p):
                    discard(p)
            folder = os.path.dirname(paths[0])
            if os.path.isdir(folder) and not os.listdir(folder):
                discard(folder)
    step("shadergraph_more", shader_graph_more)

    def prefabs_part3():
        # Session 9: per-property overrides, a variant that adds an object,
        # apply targets, Prefab Mode In Context, Replace Prefab Asset, Unpack
        # Completely. Throwaway prefab files under prefabs/_smoke9/, removed below.
        folder = os.path.join(assets_dir, "prefabs", "_smoke9")
        base, other = "prefabs/_smoke9/SmokeLamp9.scn.ron", "prefabs/_smoke9/SmokeOther9.scn.ron"
        vpath = "prefabs/_smoke9/SmokeLamp9 Variant.scn.ron"
        made = []  # entities to delete at the end

        def wait_reloaded(stem, since):
            # The file watcher hot-reloads a written prefab (its instances respawn) a moment later.
            if wait_for(lambda: any(stem in e["message"] for e in call("logs", {"since": since, "filter": "Reloaded"})["entries"]), 10):
                time.sleep(0.6)

        def child_named(ref, name):
            try:
                for c in entity(ref)["children"]:
                    if c["name"] == name:
                        return c["id"]
                    hit = child_named(c["id"], name)
                    if hit is not None:
                        return hit
            except RpcError:
                return None  # respawning right now
            return None

        try:
            cube = call("spawn", {"kind": "cube", "name": "SmokeLamp9", "position": [0, 0.5, -9]})["id"]
            call("spawn", {"kind": "sphere", "name": "SmokeBulb9", "parent": cube, "position": [0, 1.5, -9]})
            since = call("logs", {"limit": 1})["next_seq"]
            r = call("create_prefab", {"entity": cube, "path": "prefabs/_smoke9/SmokeLamp9"})
            inst = r["instance"]["id"]
            made.append(inst)
            ok("prefab_overrides", r["path"] == base, f"temp prefab {r['path']}")
            wait_reloaded("SmokeLamp9", since)
            ok("prefab_overrides", wait_for(lambda: child_named(inst, "SmokeBulb9") is not None, 10), "the instance spawned")
            time.sleep(0.3)  # the baseline settles

            # Per property: moving the bulb overrides its translation only.
            bulb = child_named(inst, "SmokeBulb9")
            call("set_transform", {"entity": bulb, "position": [0, 3, 0]})
            call("set_transform", {"entity": bulb, "scale": 2})
            r = call("prefab_overrides", {"entity": bulb})
            rows = [(o["component"], o["field"], o["kind"]) for o in r["overrides"]]
            ok("prefab_overrides", sorted(rows) == [("Transform", "scale", "property"), ("Transform", "translation", "property")], f"two properties {rows}")
            row = next(o for o in r["overrides"] if o["field"] == "translation")
            ok("prefab_overrides", "3.0" in row["value"] and row["prefab_value"] is not None and row["prefab_value"] != row["value"], f"diff {row}")
            ok("prefab_overrides", [t["target"] for t in r["apply_targets"]] == ["prefab"], f"a plain part applies to its prefab {r['apply_targets']}")
            r = call("prefab_overrides", {"entity": bulb, "action": "revert", "component": "Transform", "field": "scale"})
            ok("prefab_overrides", [o["field"] for o in r["overrides"]] == ["translation"], f"revert one property {r['overrides']}")
            ok("prefab_overrides", wait_for(lambda: close(comp(entity(bulb), "Transform")["value"]["scale"], [1, 1, 1])), "scale back, translation kept")
            since = call("logs", {"limit": 1})["next_seq"]
            r = call("prefab_apply_override", {"entity": bulb, "component": "Transform", "field": "translation"})
            ok("prefab_apply_override", r["applied_to"] == base and r["target"] == "prefab" and r["field"] == "translation", f"apply one property {r}")
            ok("prefab_apply_override", call("prefab_overrides", {"entity": inst})["overrides"] == [], "the override went into the file")
            wait_reloaded("SmokeLamp9", since)

            # A variant that adds an object under the base's bulb (in its Prefab Mode).
            r = call("prefab_create_variant", {"base": base, "path": vpath})
            ok("prefab_create_variant", r["path"] == vpath, f"variant {r['path']}")
            call("prefab_open", {"path": vpath})
            ok("prefab_open", wait_for(lambda: find_one("SmokeBulb9") is not None, 10), "the base spawns in the variant")
            call("spawn", {"kind": "empty", "name": "SmokeSword9", "parent": "SmokeBulb9"})
            info = call("prefab_variant_info", {"path": vpath})
            ok("prefab_variant_info", info["is_variant"] and info["added_objects"] == 1, f"the added object is saved in the variant {info}")
            since = call("logs", {"limit": 1})["next_seq"]
            call("prefab_close", {})
            # Leaving saved the variant; its hot reload respawns instances' parts a moment later.
            wait_reloaded("SmokeLamp9 Variant", since)
            vinst = call("spawn", {"kind": "prefab", "path": vpath, "name": "SmokeVariant9", "position": [3, 0.5, -9]})["id"]
            made.append(vinst)

            def sword_parent():
                s = find_one("SmokeSword9")
                return s and entity(s["id"])["parent"]["name"]
            ok("prefab_create_variant", wait_for(lambda: sword_parent() == "SmokeBulb9", 10), "the variant's object goes under the base's bulb")
            vbulb = entity(find_one("SmokeSword9")["id"])["parent"]["id"]
            r = call("prefab_overrides", {"entity": vbulb})
            ok("prefab_overrides", [t["target"] for t in r["apply_targets"]] == ["prefab", "outer"], f"a variant's base part: two targets {r['apply_targets']}")
            ok("prefab_apply_override", "unknown target" in call_err("prefab_apply_override", {"entity": vbulb, "component": "Transform", "target": "sideways"}), "bad target")
            call("set_transform", {"entity": vbulb, "position": [0, 2.5, 0]})
            r = call("prefab_apply_override", {"entity": vbulb, "component": "Transform", "field": "translation", "target": "outer"})
            ok("prefab_apply_override", r["applied_to"] == vpath and r["target"] == "outer", f"as override in the variant {r}")
            info = call("prefab_variant_info", {"path": vpath})
            ok("prefab_variant_info", any(o["component"] == "Transform" and o["field"] == "translation" for o in info["overrides"]), f"the variant has it {info['overrides']}")

            # Prefab Mode In Context: the scene stays, the prefab shows at the instance.
            ok("prefab_open", "missing 'path'" in call_err("prefab_open", {}), "path or instance needed")
            r = call("prefab_open", {"instance": inst})
            ok("prefab_open", r["context"] == "prefab" and r["prefab"] == base and r["in_context"] is True, f"in context {r}")
            ok("prefab_open", wait_for(lambda: find_one("SmokeBulb9") is not None, 10), "the prefab's objects are shown")
            for mode in ("gray", "hidden", "normal"):
                ok("prefab_stage", call("prefab_stage", {"context_mode": mode})["context_mode"] == mode, f"context mode {mode}")
            ok("prefab_stage", "unknown context mode" in call_err("prefab_stage", {"context_mode": "sepia"}), "bad mode")
            r = call("prefab_close", {})
            ok("prefab_close", r["context"] == "scene" and entity(inst)["name"] == "SmokeLamp9", f"back in the scene, same ids {r}")

            # Replace Prefab Asset, then undo.
            ocube = call("spawn", {"kind": "cube", "name": "SmokeOther9", "position": [6, 0.5, -9]})["id"]
            r = call("create_prefab", {"entity": ocube, "path": "prefabs/_smoke9/SmokeOther9"})
            made.append(r["instance"]["id"])
            r = call("prefab_replace", {"entity": inst, "path": other})
            ok("prefab_replace", r["prefab"] == other and comp(entity(inst), "Prefab")["value"]["path"] == other, f"replaced {r}")
            ok("prefab_replace", "does not exist" in call_err("prefab_replace", {"entity": inst, "path": "prefabs/_smoke9/NoSuch"}), "missing file")
            ok("prefab_replace", "not a prefab instance" in call_err("prefab_replace", {"entity": "SmokeSword9", "path": other}), "not an instance")
            call("undo")
            ok("prefab_replace", wait_for(lambda: comp(entity(inst), "Prefab")["value"]["path"] == base), "undo puts the old prefab back")

            # Unpack Completely: the variant instance and its base instance.
            r = call("unpack_prefab", {"entity": vinst, "completely": True})
            ok("unpack_prefab", r["instances"] >= 2 and comp(entity(r["unpacked"]["id"]), "Prefab") is None, f"unpacked completely {r}")
            made.append(r["unpacked"]["id"])
            ok("unpack_prefab", find_one("SmokeSword9") is not None, "the variant's added object stays")
        finally:
            if call("prefab_stage")["context"] != "scene":
                call("prefab_close", {"all": True, "save": False})
            for e in made:
                try:
                    call("delete", {"entity": e})
                except RpcError:
                    pass
            # The test's own files (never anything else).
            for p in (base, other, vpath):
                f = os.path.join(assets_dir, *p.split("/"))
                if p.startswith("prefabs/_smoke9/") and os.path.isfile(f):
                    discard(f)
            if os.path.isdir(folder) and not os.listdir(folder):
                discard(folder)
    step("prefab_fields", prefabs_part3)

    # --- UI: scrollbars, masks, a world-space canvas, navigation arrows --------
    def ui_world_and_scrollbars():
        canvas = call("spawn", {"kind": "ui_canvas", "name": "SmokeWorldCanvas"})["id"]
        try:
            call("set_component", {"entity": canvas, "component": "UiCanvas",
                                   "value": {"render_mode": "WorldSpace", "world_size": [400, 300], "pixels_per_unit": 100}})
            top = call("spawn", {"kind": "ui_button", "parent": canvas, "name": "SmokeNavTop"})["id"]
            bottom = call("spawn", {"kind": "ui_button", "parent": canvas, "name": "SmokeNavBottom"})["id"]
            for b, y in [(top, 80), (bottom, -80)]:
                call("set_component", {"entity": b, "component": "RectTransform",
                                       "value": {"anchored_position": [0, y], "size_delta": [200, 60]}})

            def node(i):
                return next((n for n in call("ui_layout")["nodes"] if n["id"] == i), None)
            # A world-space canvas draws into its own texture: laid out without a game camera.
            ok("ui_layout", wait_for(lambda: (node(top) or {}).get("world_canvas") == canvas, timeout=5),
               f"UI on a world-space canvas names its canvas: {node(top)}")
            ok("ui_layout", comp(entity(canvas), "UiCanvas")["value"]["render_mode"] == "WorldSpace", "render mode set")
            r = call("ui_layout", {"visualize_navigation": True})
            ok("ui_layout", r["visualize_navigation"] is True, "Visualize turns on")
            down = lambda: ((node(top) or {}).get("navigation") or {}).get("down")
            ok("ui_layout", wait_for(lambda: down() == bottom, timeout=5),
               f"the arrows: Down from the top button goes to the one under it ({down()} vs {bottom})")
            ok("ui_layout", ((node(bottom) or {}).get("navigation") or {}).get("up") == top, "and Up comes back")
            r = call("ui_layout", {"visualize_navigation": False})
            ok("ui_layout", r["visualize_navigation"] is False, "Visualize turns off")

            # GameObject > UI > Scrollbar and the Scroll View's two scrollbars.
            bar = call("spawn", {"kind": "ui_scrollbar", "parent": canvas})["id"]
            info = entity(bar)
            ok("spawn", comp(info, "UiScrollbar") is not None and any(c["name"] == "Sliding Area" for c in info["children"]),
               f"ui_scrollbar: a bar with its sliding area: {[c['name'] for c in info['children']]}")
            view = call("spawn", {"kind": "ui_scroll_view", "parent": canvas})["id"]
            names = [c["name"] for c in entity(view)["children"]]
            ok("spawn", all(n in names for n in ["Content", "Scrollbar Horizontal", "Scrollbar Vertical"]),
               f"the scroll view's content and scrollbars: {names}")
            sv = comp(entity(view), "UiScrollView")["value"]
            ok("spawn", sv["vertical_scrollbar"] == "Scrollbar Vertical" and sv["movement_type"] == "Elastic",
               f"the view names its scrollbars, Elastic like Unity: {sv}")
            # Nothing to scroll yet: Auto Hide And Expand Viewport hides the vertical bar.
            vbar = next(c["id"] for c in entity(view)["children"] if c["name"] == "Scrollbar Vertical")
            hidden = lambda: (node(vbar) or {}).get("visible") is False
            ok("ui_layout", wait_for(hidden, timeout=5), f"an unneeded scrollbar hides: {node(vbar)}")
            # A mask on the view's content.
            content = next(c["id"] for c in entity(view)["children"] if c["name"] == "Content")
            call("add_component", {"entity": content, "component": "UiMask", "value": {"show_mask_graphic": False}})
            ok("add_component", comp(entity(content), "UiMask")["value"]["show_mask_graphic"] is False, "a mask")
            # Back to screen space: the world parts go.
            call("set_component", {"entity": canvas, "component": "UiCanvas", "value": {"render_mode": "ScreenSpace"}})
            ok("ui_layout", wait_for(lambda: "world_canvas" not in (node(top) or {}), timeout=5), "screen space again")
        finally:
            call("ui_layout", {"visualize_navigation": False})
            call("delete", {"entity": canvas})
    step("ui_layout", ui_world_and_scrollbars)

    # --- Audio Mixer: groups, snapshots, exposed parameters, a sound through it while playing;
    #     then what a build of the first scene would ship ---------------------------------------
    def audio_mixer_and_build_deps():
        rel = "audio/_smoke9/smoke.mixer.ron"
        path = os.path.join(assets_dir, "audio", "_smoke9", "smoke.mixer.ron")
        if os.path.exists(path):
            discard(path)
        sound = None
        try:
            r = call("mixer_create", {"path": "audio/_smoke9/smoke", "open": True})
            names = [g["name"] for g in r["groups"]]
            ok("mixer_create", r["path"] == rel and os.path.exists(path), f"{r.get('path')}")
            ok("mixer_create", names == ["Master", "Music", "SFX", "UI", "Voice"] and r["start_snapshot"] == "Snapshot", f"{names}")
            ok("mixer_create", {"MusicVolume", "SFXVolume"} <= {e["name"] for e in r["exposed"]}, f"{r['exposed']}")
            ok("mixer_create", "exists" in call_err("mixer_create", {"path": rel}), "an existing file is not overwritten")

            r = call("mixer_edit", {"path": rel, "ops": [
                {"op": "add_group", "name": "Steps", "parent": "SFX"},
                {"op": "set_volume", "group": "SFX", "db": -6},
                {"op": "add_snapshot", "name": "Quiet"},
                {"op": "set_volume", "group": "Music", "db": -20, "snapshot": "Quiet"},
                {"op": "set_group", "name": "UI", "mute": True},
            ]})
            g = {x["name"]: x for x in r["groups"]}
            ok("mixer_edit", g["Steps"]["parent"] == "SFX" and g["SFX"]["volumes"]["Snapshot"] == -6
               and g["Music"]["volumes"]["Quiet"] == -20 and g["UI"]["mute"], f"{g}")
            ok("mixer_edit", r["saved"] and not r["unsaved"] and "Quiet" in r["snapshots"], f"saved {r['saved']}")
            with open(path, encoding="utf-8") as f:
                text = f.read()
            ok("mixer_edit", "Steps" in text and "Quiet" in text, "written to the file")
            ok("mixer_edit", "op 0" in call_err("mixer_edit", {"path": rel, "ops": [{"op": "remove_group", "name": "Master"}]}), "Master stays")
            err = call_err("mixer_edit", {"path": rel, "ops": [{"op": "set_volume", "group": "Music", "db": -3},
                                                               {"op": "set_volume", "group": "Music", "db": 99}]})
            ok("mixer_edit", "op 1" in err, err)
            r = call("mixer_info", {"path": rel})
            ok("mixer_edit", {x["name"]: x for x in r["groups"]}["Music"]["volumes"]["Snapshot"] == 0, "all or none")
            ok("mixer_edit", "play" in call_err("mixer_edit", {"path": rel, "ops": [{"op": "transition_to", "snapshot": "Quiet"}]}),
               "live ops need Play")
            # One undo step for the five ops.
            call("undo")
            ok("mixer_edit", "Steps" not in [x["name"] for x in call("mixer_info", {"path": rel})["groups"]], "undo takes the edit back")
            call("redo")
            ok("mixer_edit", "Steps" in [x["name"] for x in call("mixer_info", {"path": rel})["groups"]], "redo")

            # A looping sound through Steps (SFX at -6 dB above it).
            ogg = None
            for dirpath, _, files in os.walk(assets_dir):
                for name in files:
                    if name.lower().endswith(".ogg") and "_imported" not in dirpath:
                        ogg = os.path.relpath(os.path.join(dirpath, name), assets_dir).replace("\\", "/")
                        break
                if ogg:
                    break
            sound = call("spawn", {"kind": "empty", "name": "SmokeMixerSound", "position": [0, 0, 0], "select": False})["id"]
            call("add_component", {"entity": sound, "component": "AudioSource3d",
                                   "value": {"path": ogg or "", "output": rel + "#Steps", "looped": True, "volume": 0.05}})
            info = call("mixer_info", {"path": rel})
            ok("mixer_info", any(x["group"] == "Steps" for x in info["routed"]), f"routed {info['routed']}")
            ok("mixer_info", wait_for(lambda: "window" in call("mixer_info", {"path": rel}), 5), "the Audio Mixer window draws it")
            win = call("mixer_info", {"path": rel}).get("window") or {}
            ok("mixer_info", {"Master", "Steps"} <= {s["group"] for s in win.get("strips", [])}, f"strips {win.get('strips')}")
            ok("mixer_info", any(m["path"] == rel for m in call("mixer_info")["mixers"]), "listed with the project's mixers")

            call("play")
            ok("mixer_info", wait_for(lambda: call("info")["simulation"] == "Playing"), "state Playing")
            ok("mixer_info", wait_for(lambda: (call("mixer_info", {"path": rel})["live"] or {}).get("snapshot") == "Snapshot", 5),
               "live at the start snapshot")
            live = call("mixer_info", {"path": rel})["live"] or {"gains": {}}
            ok("mixer_info", abs(live["gains"].get("Steps", 0) - 10 ** (-6 / 20)) < 1e-3 and live["gains"].get("UI") == 0, f"{live['gains']}")
            r = call("mixer_edit", {"path": rel, "ops": [{"op": "set_param", "name": "SFXVolume", "db": -80}]})
            ok("mixer_edit", r["live"]["gains"]["Steps"] == 0 and r["live"]["overrides"]["SFXVolume"] == -80, f"{r['live']}")
            r = call("mixer_edit", {"path": rel, "ops": [{"op": "clear_param", "name": "SFXVolume"},
                                                        {"op": "transition_to", "snapshot": "Quiet", "seconds": 0.5}]})
            ok("mixer_edit", r["live"]["snapshot"] == "Quiet" and not r["live"]["overrides"], f"{r['live']}")
            ok("mixer_info", wait_for(lambda: abs(call("mixer_info", {"path": rel})["live"]["volumes"]["Music"] + 20) < 0.01, 5),
               "the transition reaches Quiet")
            # Edit in Play Mode: a file edit reaches the running game.
            call("mixer_edit", {"path": rel, "ops": [{"op": "set_volume", "group": "Voice", "db": -12, "snapshot": "Quiet"}]})
            ok("mixer_edit", wait_for(lambda: abs(call("mixer_info", {"path": rel})["live"]["volumes"]["Voice"] + 12) < 0.01, 3),
               "an edit while playing is heard at once")
            call("stop")
            ok("mixer_info", wait_for(lambda: call("info")["simulation"] == "Editing"), "stopped")
            ok("mixer_info", call("mixer_info", {"path": rel})["live"] is None, "no live state while editing")

            # What a build of the first scene ships (from the files on disk: the smoke mixer is used by none).
            startup = call("project_settings")["settings"]["startup_scene"]
            d = call("build_dependencies", {"scene": startup})
            paths = [f["path"] for f in d["files"]]
            ok("build_dependencies", startup in paths and d["scenes"] == [startup] and d["included"] == len(paths), d["summary"])
            ok("build_dependencies", all(f["reason"] for f in d["files"]) and d["included_bytes"] > 0, "reasons and sizes")
            full = call("build_dependencies")
            ok("build_dependencies", full["included"] >= d["included"], full["summary"])
            if full["strip_unused_assets"]:
                ok("build_dependencies", any(f["path"] == rel for f in full["excluded_files"]), "an unused mixer is left out")

            # Deleted and made again under the same name: the starter mixer, not the edited one.
            if sound is not None:
                call("delete", {"entity": sound})
                sound = None
            call("delete_asset", {"path": rel})
            again = call("mixer_create", {"path": rel})
            ok("mixer_create", [g["name"] for g in again["groups"]] == ["Master", "Music", "SFX", "UI", "Voice"],
               f"a mixer made where a deleted one was is a new mixer: {[g['name'] for g in again['groups']]}")
        finally:
            if call("info")["simulation"] != "Editing":
                call("stop")
                wait_for(lambda: call("info")["simulation"] == "Editing")
            if sound is not None:
                try:
                    call("delete", {"entity": sound})
                except RpcError:
                    pass
            call("show_tab", {"tab": "scene"})
            if os.path.exists(path):
                discard(path)
            folder = os.path.dirname(path)
            if os.path.isdir(folder) and not os.listdir(folder):
                discard(folder)
    step("mixer_create", audio_mixer_and_build_deps)

    # --- Lighting: the procedural sky lights the scene; a reflection probe bakes into lighting/<scene>/ ----
    def lighting():
        probe = None
        env_id = None
        env_before = None
        written = []
        st = {}
        try:
            r = call("lighting")
            if r["environment"]:
                env_id = r["environment"]["entity"]["id"]
                env_before = r["environment"]["value"]
            g0 = r["generation"]["generated"]
            r = call("lighting", {"settings": {"sky": {"kind": "Procedural", "procedural": {"atmosphere_thickness": 1.2}},
                                               "ambient_source": "Skybox",
                                               "reflections": {"source": "Skybox", "resolution": "R32"}}})
            env_id = r["environment"]["entity"]["id"]
            value = r["environment"]["value"]
            ok("lighting", value["sky"]["kind"] == "Procedural" and value["ambient_source"] == "Skybox"
               and value["reflections"]["resolution"] == "R32", f"settings: {value}")

            def generated():
                st["r"] = call("lighting")
                g = st["r"]["generation"]
                return g["generated"] > g0 and g["status"] == "idle"
            ok("lighting", wait_for(generated, 30), f"the sky's maps are made: {st.get('r', {}).get('generation')}")
            g = st["r"]["generation"]
            ok("lighting", g["error"] is None and g["maps"] and g["maps"]["skybox"] and g["maps"]["environment_light"],
               f"sky and environment light: {g}")
            ok("lighting", "settings" in call_err("lighting", {"settings": 5}), "settings must be an object")
            ok("lighting", call("lighting", {"scene_view_skybox": False})["scene_view_skybox"] is False, "Scene view Skybox off")
            ok("lighting", call("lighting", {"scene_view_skybox": True})["scene_view_skybox"] is True, "and on again")
            # A small probe, baked.
            probe = call("spawn", {"kind": "reflection_probe", "name": "SmokeProbe", "position": [40, 1, 40], "select": False})["id"]
            call("set_component", {"entity": probe, "component": "ReflectionProbe",
                                   "value": {"resolution": "R16", "size": [4, 4, 4]}})
            r = call("lighting_bake", {"probes": [probe]})
            started = r["started"][0] if r["started"] else {}
            written = [f for f in (started.get("file"), started.get("diffuse_file")) if f]
            ok("lighting_bake", started.get("file", "").startswith(r["folder"] + "/probe_") and started["file"].endswith(".ktx2")
               and started["diffuse_file"].endswith("_diffuse.ktx2"), f"files: {r}")

            def baked():
                st["p"] = [x for x in call("lighting")["probes"] if x["entity"]["id"] == probe]
                return bool(st["p"]) and st["p"][0]["bake"] is not None and st["p"][0]["bake"]["state"] in ("done", "failed")
            ok("lighting_bake", wait_for(baked, 60), f"the bake ends: {st.get('p')}")
            mine = st["p"][0]
            ok("lighting_bake", mine["bake"]["state"] == "done" and mine["baked"] == started["file"]
               and mine["baked_diffuse"] == started["diffuse_file"]
               and all(os.path.isfile(os.path.join(assets_dir, f)) for f in written), f"baked: {mine}")
            with open(os.path.join(assets_dir, started["file"]), "rb") as fh:
                head = fh.read(48)
            magic = bytes([0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A])
            ok("lighting_bake", head[:12] == magic and int.from_bytes(head[12:16], "little") == 97
               and int.from_bytes(head[20:24], "little") == 16 and int.from_bytes(head[36:40], "little") == 6
               and int.from_bytes(head[40:44], "little") == 5, "a 16 px Rgba16Float cube KTX2 with 5 mips")
            ok("lighting_bake", "no ReflectionProbe" in call_err("lighting_bake", {"probes": [env_id]}), "not a probe")
        finally:
            if probe is not None:
                try:
                    call("delete", {"entity": probe})
                except RpcError:
                    pass
            if env_id is not None and env_before is not None:
                try:
                    call("set_component", {"entity": env_id, "component": "Environment", "value": env_before, "merge": False})
                except RpcError:
                    pass
            for f in written:
                path = os.path.join(assets_dir, f)
                if os.path.isfile(path):
                    discard(path)
            if written:
                d = os.path.dirname(os.path.join(assets_dir, written[0]))
                if os.path.isdir(d) and not os.listdir(d):
                    discard(d)
                top = os.path.join(assets_dir, "lighting")
                if os.path.isdir(top) and not os.listdir(top):
                    discard(top)
    step("lighting", lighting)

    # --- Property clips and the Animation window: a door that opens and a lamp that dims;
    #     preview (the scene comes back exactly), record, events, Play ------------------------------
    def animation_clips():
        rel = "animations/_smoke9/smoke_door.anim.ron"
        folder = os.path.join(assets_dir, "animations", "_smoke9")
        path = os.path.join(folder, "smoke_door.anim.ron")
        names = ["SmokeDoorHinge"]
        try:
            if os.path.exists(path):
                discard(path)
            hinge = call("spawn", {"kind": "empty", "name": "SmokeDoorHinge", "position": [70, 0, 70], "select": False})["id"]
            call("spawn", {"kind": "cube", "name": "SmokeDoorPanel", "parent": hinge, "position": [0.75, 1, 0], "select": False})
            call("spawn", {"kind": "point_light", "name": "SmokeDoorLamp", "parent": hinge, "position": [0, 2, 0], "select": False})
            r = call("anim_clip_create", {"path": rel, "root": hinge, "length": 1.0, "fps": 30})
            ok("anim_clip_create", os.path.exists(path) and r["frame_rate"] == 30 and r["frames"] == 30, f"created: {r.get('path')}")
            anim = comp(entity(hinge), "Animation")
            ok("anim_clip_create", anim is not None and anim["value"]["clip"] == rel, f"on the hinge's Animation: {anim}")
            ok("anim_clip_create", "exists" in call_err("anim_clip_create", {"path": rel}), "an existing file is refused")

            ops = [
                {"op": "set_key", "component": "Transform", "field": "rotation.y", "time": 0.0, "value": 0},
                {"op": "set_key", "component": "Transform", "field": "rotation.y", "time": 1.0, "value": 90},
                {"op": "set_key", "object": "SmokeDoorLamp", "component": "PointLight", "field": "intensity", "frame": 0, "value": "current"},
                {"op": "set_key", "object": "SmokeDoorLamp", "component": "PointLight", "field": "intensity", "frame": 30, "value": 10},
                {"op": "add_event", "time": 0.5, "function": "Creak", "argument": 2},
            ]
            r = call("anim_clip_edit", {"path": rel, "entity": hinge, "ops": ops})
            ok("anim_clip_edit", len(r["tracks"]) == 2 and len(r["tracks"][0]["keys"]) == 2 and r["events"][0]["function"] == "Creak",
               f"tracks {[t['label'] for t in r['tracks']]}, events {r['events']}")
            ok("anim_clip_edit", "op 0" in call_err("anim_clip_edit", {"path": rel, "ops": [{"op": "explode"}]}), "a bad op names it")
            r = call("anim_clip_edit", {"path": rel, "ops": [{"op": "set_key", "object": "Nope", "component": "Transform", "field": "translation.x", "time": 0, "value": 1, "stepped": False}]})
            missing = len(r["tracks"]) - 1
            with open(path, encoding="utf-8") as f:
                text = f.read()
            ok("anim_clip_edit", "rotation.y" in text and "Creak" in text and "SmokeDoorLamp" in text, "written to the file")

            info = call("anim_clip_info", {"path": rel, "entity": hinge, "time": 0.5})
            b = info["bindings"]
            ok("anim_clip_info", b[0]["bound"] and b[1]["bound"] and not b[missing]["bound"] and "Nope" in (b[missing]["error"] or ""),
               f"bindings {b}")
            ok("anim_clip_info", abs(b[0]["sampled"] - 45) < 0.5, f"rotation.y at 0.5 s: {b[0]['sampled']}")
            ok("anim_clip_info", any(f["component"] == "PointLight" and f["property"] == "intensity" for f in info["fields"]), "fields list the lamp")
            ok("anim_clip_info", rel in info["clips_of_entity"], f"clips {info['clips_of_entity']}")
            call("anim_clip_edit", {"path": rel, "ops": [{"op": "remove_track", "track": missing}]})

            # Preview: sampled while editing; the scene goes back exactly.
            dirty = call("info")["unsaved_changes"]
            r = call("anim_preview", {"entity": hinge, "time": 1.0})
            ok("anim_preview", r["previewing"] and r["clip"] == rel and r["frame"] == 30, f"preview: {r}")
            ok("anim_preview", abs(entity(hinge)["transform"]["rotation"][1] - 90) < 0.5, f"the door is open: {entity(hinge)['transform']['rotation']}")
            lamp = comp(entity("SmokeDoorLamp"), "PointLight")["value"]["intensity"]
            ok("anim_preview", abs(lamp - 10) < 0.01, f"the lamp is dimmed: {lamp}")
            r = call("anim_preview", {"stop": True})
            ok("anim_preview", not r["previewing"] and abs(entity(hinge)["transform"]["rotation"][1]) < 1e-3, "stop puts the door back")
            ok("anim_preview", call("info")["unsaved_changes"] == dirty, "previewing doesn't change the scene")

            # Record: moving the panel at 0.5 s keys its position there; undo takes the keys back.
            call("anim_preview", {"entity": hinge, "time": 0.5, "record": True})
            call("set_transform", {"entity": "SmokeDoorPanel", "position": [0.75, 2, 0]})
            info = call("anim_clip_info", {"path": rel})
            panel = [t for t in info["tracks"] if t["path"] == "SmokeDoorPanel" and t["field"].startswith("translation.")]
            ok("anim_preview", len(panel) == 3 and any(t["field"] == "translation.y" and abs(t["keys"][0]["value"] - 2) < 1e-3 and t["keys"][0]["frame"] == 15 for t in panel),
               f"recorded tracks {[(t['field'], t['keys']) for t in panel]}")
            call("anim_preview", {"stop": True})
            ok("anim_preview", abs(entity("SmokeDoorPanel")["transform"]["position"][1] - 1) < 1e-3, "the recorded value goes back after the preview")
            call("undo")
            info = call("anim_clip_info", {"path": rel})
            ok("anim_preview", not any(t["path"] == "SmokeDoorPanel" for t in info["tracks"]), "undo takes the recorded keys back")

            # The window draws it.
            call("anim_clip_info", {"path": rel, "entity": hinge, "open": True})
            ok("anim_clip_info", wait_for(lambda: "window" in call("anim_clip_info", {"path": rel}), 5), "the Animation window draws it")
            w = call("anim_clip_info", {"path": rel})["window"]
            ok("anim_clip_info", len(w["keys"]) >= 4 and len(w["events"]) == 1, f"window keys {len(w['keys'])}, events {len(w['events'])}")

            # Play: the Animation plays it automatically.
            call("play")
            ok("anim_preview", wait_for(lambda: call("info")["simulation"] == "Playing"), "state Playing")
            ok("anim_preview", wait_for(lambda: abs(entity("SmokeDoorHinge")["transform"]["rotation"][1] - 90) < 1.0, 5), "the clip plays on Play")
            live = comp(entity("SmokeDoorHinge"), "AnimationLive")
            ok("anim_preview", live is not None and live["value"]["clip"] == rel, f"AnimationLive {live}")
        finally:
            try:
                call("anim_preview", {"stop": True})
            except RpcError:
                pass
            if call("info")["simulation"] != "Editing":
                call("stop")
                wait_for(lambda: call("info")["simulation"] == "Editing")
            for n in names:
                try:
                    call("delete", {"entity": n})
                except RpcError:
                    pass
            call("show_tab", {"tab": "scene"})
            if os.path.exists(path):
                discard(path)
            if os.path.isdir(folder) and not os.listdir(folder):
                discard(folder)
    step("anim_clip_create", animation_clips)


    # --- The Recorder: a second of the editor window to an .mp4 -----------------------------------
    def recorder():
        rel = "recordings/_smoke_record.mp4"
        path = os.path.join(project_dir, *rel.split("/"))
        try:
            r = call("record", {"action": "start", "path": rel, "fps": 15})
            ok("record", r["state"] == "recording" and r["path"].replace("\\", "/").endswith(rel), f"start: {r}")
            ok("record", call_err("record", {"action": "start", "path": rel}) is not None, "a second start is refused")
            time.sleep(1.2)
            r = call("record", {"action": "stop"})
            ok("record", r["state"] in ("finishing", "idle"), f"stop: {r}")
            ok("record", wait_for(lambda: call("record")["state"] == "idle", 15), "the file is finished")
            r = call("record")
            if r.get("error") and "ffmpeg" in r["error"]:
                print(f"  (no ffmpeg here: {r['error']})")
                ok("record", True, "no ffmpeg")
            else:
                ok("record", r["exists"] and r["frames"] > 0 and r["seconds"] > 0.5, f"done: {r}")
        finally:
            if call("record")["state"] == "recording":
                call("record", {"action": "stop"})
                wait_for(lambda: call("record")["state"] == "idle", 15)
            for f in (path, path[:-4] + ".ffmpeg.log"):
                if os.path.exists(f):
                    discard(f)
            folder = os.path.dirname(path)
            if os.path.isdir(folder) and not os.listdir(folder):
                discard(folder)
    step("record", recorder)

    def build():
        if args.skip_build:
            print("  (editor.build skipped: --skip-build)")
            ok("build", "editor.build" in [m["method"] for m in call("help")], "skipped")
            return
        r = call("build")
        ok("build", os.path.exists(r["exe"]) and r["running"] is False, f"{r}")
        ok("build", os.path.exists(os.path.join(r["dir"], "assets")), "assets copied")
        ok("build", os.path.exists(r["report"]["file"]) and r["report"]["included"] > 0, f"report {r['report']}")
    step("build", build)


if __name__ == "__main__":
    sys.exit(main())
