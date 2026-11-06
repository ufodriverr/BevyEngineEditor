"""Tiny JSON-RPC client for the editor on port 15801.
   python tools/rpc.py <method> '<json params>'     (method without 'editor.' prefix works)
   python tools/rpc.py <method> @file.json
"""
import json, sys, time, urllib.request

URL = "http://127.0.0.1:15801"


def call(method, params=None, timeout=120):
    if "." not in method:
        method = "editor." + method
    body = {"jsonrpc": "2.0", "id": 1, "method": method}
    if params is not None:
        body["params"] = params
    req = urllib.request.Request(URL, data=json.dumps(body).encode(), headers={"Content-Type": "application/json"})
    t = time.time()
    with urllib.request.urlopen(req, timeout=timeout) as r:
        out = json.loads(r.read())
    dt = time.time() - t
    if "error" in out:
        raise RuntimeError(f"{method}: {out['error'].get('message')}")
    return out["result"], dt


def batch(cmds, continue_on_error=True):
    res, _ = call("batch", {"commands": [{"method": m if "." in m else "editor." + m, "params": p} for m, p in cmds],
                            "continue_on_error": continue_on_error})
    return res


if __name__ == "__main__":
    m = sys.argv[1]
    p = None
    if len(sys.argv) > 2:
        a = sys.argv[2]
        p = json.load(open(a[1:])) if a.startswith("@") else json.loads(a)
    try:
        r, dt = call(m, p)
        print(json.dumps(r, indent=1)[:20000])
        print(f"({dt*1000:.0f} ms)", file=sys.stderr)
    except Exception as e:
        print("ERROR:", e)
        sys.exit(1)
