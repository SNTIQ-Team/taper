"""Re-check the 'unexpected' paths of compare-competence.json against two more intended classes:
jobcenter_typed (only legal_form null -> gE/zkT on cards, from the BA register) and graph_new_nodes (only added nodes/edges)."""
import json, sys
from collections import Counter
sys.path.insert(0, ".")
import requests
from compare_answers import serve
from compare_competence import untyped, without_benefit
W, T = sys.argv[1], sys.argv[2]
r = json.load(open(W + "/compare-competence.json"))
p1, o1 = serve(T + "/sntiq-taper-b", T + "/after4.sqlite"); p2, o2 = serve(W + "/db/sntiq-taper-final", W + "/db/after2.sqlite")
def strip_form(v, before):
    if isinstance(v, dict):
        return {k: (None if k == "legal_form" and not before else strip_form(x, before)) for k, x in v.items()}
    if isinstance(v, list):
        return [strip_form(x, before) for x in v]
    return v
def forms(v, out):
    if isinstance(v, dict):
        if "legal_form" in v and "id" in v: out[v["id"]] = v["legal_form"]
        for x in v.values(): forms(x, out)
    elif isinstance(v, list):
        for x in v: forms(x, out)
    return out
c, bad = Counter(), []
try:
    for u in r["unexpected"]:
        a = requests.get(o1 + u["path"], params=u["args"]).json(); b = requests.get(o2 + u["path"], params=u["args"]).json()
        fa, fb = forms(a, {}), forms(b, {})
        typed_only = all(fa.get(i) == fb[i] or (fa.get(i) is None and fb[i] in ("gE", "zkT")) for i in fb)
        if typed_only and strip_form(without_benefit(untyped(b)), False) == strip_form(a, False):
            c["jobcenter_typed"] += 1; continue
        if u["path"] == "/graph":
            na = {n["id"] if isinstance(n, dict) else n[0]: n for n in a["nodes"]}; nb = {n["id"] if isinstance(n, dict) else n[0]: n for n in b["nodes"]}
            if all(nb.get(k) == v for k, v in na.items()) and {k: v for k, v in a.items() if k not in ("nodes",)} == {k: v for k, v in b.items() if k not in ("nodes",)}:
                c[f"graph_new_nodes(+{len(nb) - len(na)})"] += 1; continue
        c["still_unexpected"] += 1; bad.append(u)
finally:
    for p in (p1, p2): p.terminate()
print(json.dumps(dict(c))); [print("STILL", b) for b in bad[:10]]
json.dump({"classes": dict(c), "still_unexpected": bad}, open(W + "/compare-competence-unexpected-classified.json", "w"), indent=1)
