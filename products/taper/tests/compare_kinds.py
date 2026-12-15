"""Compare two registers (same snapshots, same --built-at) over every office kind and classify
each difference: in an allowed (kind, Land) scope, a change of only the "kind" label of cards,
or unexpected. Exits 1 on any unexpected difference.

usage: compare_kinds.py --binary B --before X --after Y --allow sozialamt@09 [--stride 3] [--receipt out.json]
"""
import argparse, json, sqlite3, sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import requests
from compare_answers import serve

def strip_kind(v):
    if isinstance(v, dict): return {k: strip_kind(x) for k, x in v.items() if k != "kind" or not isinstance(x, str)}
    if isinstance(v, list): return [strip_kind(x) for x in v]
    return v

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for k in ("binary", "before", "after"): ap.add_argument("--" + k, required=True)
    ap.add_argument("--allow", action="append", default=[]); ap.add_argument("--stride", type=int, default=3); ap.add_argument("--receipt")
    a = ap.parse_args()
    allowed = [tuple(x.split("@")) for x in a.allow]
    with sqlite3.connect(f"file:{a.before}?immutable=1", uri=True) as c:
        ags = [r[0] for r in c.execute("SELECT ags FROM gemeinde ORDER BY ags")]
        kinds = [r[0] for r in c.execute("SELECT kind FROM authority_kind ORDER BY kind")]
        ids = [r[0] for r in c.execute("SELECT id FROM authority ORDER BY id")]
        courts = LABELS = None
    office = [k for k in kinds if k not in {"amtsgericht","landgericht","oberlandesgericht","oberstes_landesgericht","bundesgericht","verfassungsgericht","sozialgericht","landessozialgericht","verwaltungsgericht","oberverwaltungsgericht","arbeitsgericht","landesarbeitsgericht","finanzgericht"}]
    paths = []
    for i, g in enumerate(ags):
        for k in office:
            if any(k == ak and g.startswith(al) for ak, al in allowed) or i % a.stride == 0:
                paths.append(("/resolve/authority", {"ags": g, "kind": k}))
    paths += [(f"/authorities/{i}", {}) for i in ids]
    p1, o1 = serve(a.binary, a.before); p2, o2 = serve(a.binary, a.after)
    s = requests.Session()
    def pair(pa):
        path, args = pa
        x = s.get(o1 + path, params=args, timeout=30); y = s.get(o2 + path, params=args, timeout=30)
        return path, args, x.status_code, x.json(), y.status_code, y.json()
    count, unexpected = Counter(), []
    try:
        with ThreadPoolExecutor(4) as pool:
            for path, args, s1, b1, s2, b2 in pool.map(pair, paths):
                if (s1, b1) == (s2, b2): count["identical"] += 1; continue
                k, g = args.get("kind"), args.get("ags", "")
                if any(k == ak and g.startswith(al) for ak, al in allowed): count[f"allowed {k}"] += 1
                elif s1 == s2 and strip_kind(b1) == strip_kind(b2): count["card kind label only"] += 1
                else: unexpected.append((path, args)); count["unexpected"] += 1
    finally:
        for p in (p1, p2): p.terminate(); p.wait(5)
    report = {"paths": len(paths), "classes": dict(count), "unexpected": unexpected[:100]}
    if a.receipt: open(a.receipt, "w").write(json.dumps(report, ensure_ascii=False, indent=1) + "\n")
    print(json.dumps({k: v for k, v in report.items() if k != "unexpected"}, ensure_ascii=False))
    for u in unexpected[:20]: print("UNEXPECTED", u)
    sys.exit(1 if unexpected else 0)

if __name__ == "__main__":
    main()
