import json, sys
sys.path.insert(0, __file__.rsplit("\\", 1)[0].rsplit("/", 1)[0])
from rpc import call
since = int(sys.argv[1]) if len(sys.argv) > 1 else 0
flt = sys.argv[2] if len(sys.argv) > 2 else None
p = {"limit": 200, "since": since, "level": "info"}
if flt: p["filter"] = flt
r = call("logs", p)["result"]
items = [v for k, v in r.items() if isinstance(v, list)][0]
for l in items:
    print(l.get("seq"), l["level"][:1], l["message"][:400])
print("next_seq", r.get("next_seq"))
