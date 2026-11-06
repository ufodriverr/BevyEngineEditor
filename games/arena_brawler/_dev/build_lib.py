"""Helpers to build Ashen Circle content through the editor API."""
import json, sys, os
sys.path.insert(0, os.path.dirname(__file__))
from rpc import call

LOG = []


def rgba(r, g, b, a=1.0):
    return {"LinearRgba": {"red": r, "green": g, "blue": b, "alpha": a}}


def srgba(r, g, b, a=1.0):
    return {"Srgba": {"red": r, "green": g, "blue": b, "alpha": a}}


class B:
    """Collects editor.* commands and runs them as one batch."""

    def __init__(self):
        self.cmds = []

    def add(self, method, params):
        self.cmds.append({"method": "editor." + method, "params": params})
        return self

    def spawn(self, kind, name, pos=(0, 0, 0), parent=None, rot=None, scale=None, color=None, path=None):
        p = {"kind": kind, "name": name, "position": list(pos), "select": False}
        if parent is not None:
            p["parent"] = parent
        if rot is not None:
            p["rotation"] = list(rot)
        if scale is not None:
            p["scale"] = scale if isinstance(scale, (int, float)) else list(scale)
        if color is not None:
            p["color"] = color
        if path is not None:
            p["path"] = path
        return self.add("spawn", p)

    def comp(self, entity, component, value=None):
        p = {"entity": entity, "component": component}
        if value is not None:
            p["value"] = value
        return self.add("set_component", p)

    def mat(self, entity, **kw):
        kw["entity"] = entity
        return self.add("set_material", kw)

    def run(self, label="batch", stop=True):
        if not self.cmds:
            return []
        r = call("batch", {"commands": self.cmds, "continue_on_error": not stop})
        self.cmds = []
        if "error" in r:
            print(label, "RPC ERROR", r["error"])
            raise SystemExit(1)
        res = r["result"]
        errs = [x for x in res if "error" in x or "skipped" in x]
        print(f"{label}: {len(res)} cmds, {len(errs)} errors, {r['_ms']} ms")
        for e in errs[:10]:
            print("   ", json.dumps(e)[:400])
        if errs and stop:
            raise SystemExit(1)
        return res


def one(method, params=None):
    r = call(method, params)
    if "error" in r:
        print(method, "ERROR", r["error"])
        return None
    return r["result"]


def script(path, **params):
    ps = []
    for k, v in params.items():
        if isinstance(v, bool):
            val = {"Bool": v}
        elif isinstance(v, (int, float)) and not isinstance(v, bool):
            val = {"Number": float(v)}
        elif isinstance(v, (list, tuple)):
            val = {"Vec3": list(v)}
        else:
            val = {"Text": v}
        ps.append({"name": k, "value": val})
    return {"path": path, "params": ps}
