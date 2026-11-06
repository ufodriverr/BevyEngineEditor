"""Tiny JSON-RPC client for my editor (port 15802).
Usage: python rpc.py <method> [json-params | @file.json]
       python rpc.py batch @commands.json   (list of [method, params])
"""
import json, sys, time, urllib.request

URL = "http://127.0.0.1:15802"


def call(method, params=None, timeout=120):
    if not method.startswith(("editor.", "world.", "registry.", "rpc.", "schedule.")):
        method = "editor." + method
    body = {"jsonrpc": "2.0", "id": 1, "method": method}
    if params is not None:
        body["params"] = params
    req = urllib.request.Request(URL, json.dumps(body).encode(), {"Content-Type": "application/json"})
    t = time.time()
    with urllib.request.urlopen(req, timeout=timeout) as r:
        res = json.loads(r.read())
    res["_ms"] = int((time.time() - t) * 1000)
    return res


def batch(cmds, continue_on_error=False):
    return call("batch", {"commands": [{"method": "editor." + m if not m.startswith("editor.") else m, "params": p} for m, p in cmds],
                          "continue_on_error": continue_on_error})


if __name__ == "__main__":
    m = sys.argv[1]
    p = None
    if len(sys.argv) > 2:
        a = sys.argv[2]
        p = json.load(open(a[1:], encoding="utf-8")) if a.startswith("@") else json.loads(a)
    if m == "batch" and isinstance(p, list):
        r = batch(p, True)
    else:
        r = call(m, p)
    print(json.dumps(r, indent=1)[:20000])
