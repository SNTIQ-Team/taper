"""Before/after comparison for the status-aware competence change: every Gemeinde × every office kind
of the BEFORE register (stride configurable), every authority detail page, plus /stats and /graph.
Each difference is classified; only the intended classes are allowed:

  supervision_typed     only supervision_types on supervisory cards and supervision_type /
                        legal_basis / statutory_basis on supervisory (rank > 0) assignments were added
  detail_benefit_kinds  an authority detail page whose competence_summary gained benefit-kind rows
  stats_counts          /stats: competence, active-authority and caveat counts grew
  sources_override_count /sources: only the count of override-sourced authorities grew (new supervisor cards)
Anything else is unexpected (exit 1).

usage: compare_competence.py --before-binary B0 --before X --after-binary B1 --after Y [--stride 1] [--receipt out.json]
"""
import argparse, json, sqlite3, sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import requests
from compare_answers import serve

BENEFIT = {"sgb2_traeger", "sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich", "sgb12_ueberortlich",
           "asylblg_grund", "asylblg_analog", "asylblg_aufnahme"}
GROWS = {"competences", "authorities_active", "caveats"}  # new rows, 9 new supervisor cards, Land caveats
COURTS = {"amtsgericht", "landgericht", "oberlandesgericht", "oberstes_landesgericht", "bundesgericht", "verfassungsgericht",
          "sozialgericht", "landessozialgericht", "verwaltungsgericht", "oberverwaltungsgericht", "arbeitsgericht",
          "landesarbeitsgericht", "finanzgericht", "eu_court", "staatsanwaltschaft", "generalstaatsanwaltschaft"}

def untyped(b):
    if not isinstance(b, dict):
        return b
    b = json.loads(json.dumps(b))
    for c in b.get("supervisory", []) or []:
        c.pop("supervision_types", None)
    for a in b.get("assignments", []) or []:
        if a.get("rank", 0) > 0:
            for k in ("supervision_type", "legal_basis"):
                a.pop(k, None)
            if (a.get("statutory_basis") or {}).get("source") == "competence.legal_basis":
                a["statutory_basis"] = {"status": "not_recorded", "evidence_ids": [], "note": "No statutory assignment is recorded for this relation; the register observation is the only evidence."}
    return b

def without_benefit(b):
    if not isinstance(b, dict):
        return b
    b = json.loads(json.dumps(b))
    if isinstance(b.get("competence_summary"), list):
        b["competence_summary"] = [r for r in b["competence_summary"] if r.get("kind") not in BENEFIT]
    return b

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for k in ("before-binary", "before", "after-binary", "after"):
        ap.add_argument("--" + k, required=True)
    ap.add_argument("--stride", type=int, default=1); ap.add_argument("--receipt")
    a = ap.parse_args()
    with sqlite3.connect(f"file:{a.before}?immutable=1", uri=True) as c:
        ags = [r[0] for r in c.execute("SELECT ags FROM gemeinde ORDER BY ags")]
        kinds = [r[0] for r in c.execute("SELECT kind FROM authority_kind ORDER BY kind") if r[0] not in COURTS]
        ids = [r[0] for r in c.execute("SELECT id FROM authority ORDER BY id")]
    paths = [("/resolve/authority", {"ags": g, "kind": k}) for i, g in enumerate(ags) if i % a.stride == 0 for k in kinds]
    paths += [(f"/authorities/{i}", {}) for i in ids] + [("/stats", {}), ("/graph", {"v": "5"}), ("/sources", {}), ("/matters", {})]
    p1, o1 = serve(a.before_binary, a.before); p2, o2 = serve(a.after_binary, a.after)
    s = requests.Session()
    def pair(pa):
        path, args = pa
        x = s.get(o1 + path, params=args, timeout=60); y = s.get(o2 + path, params=args, timeout=60)
        return path, args, x.status_code, x.json(), y.status_code, y.json()
    count, unexpected, per_kind = Counter(), [], Counter()
    try:
        with ThreadPoolExecutor(4) as pool:
            for path, args, s1, b1, s2, b2 in pool.map(pair, paths):
                if (s1, b1) == (s2, b2):
                    count["identical"] += 1; continue
                if s1 == s2 and untyped(b2) == b1:
                    count["supervision_typed"] += 1; per_kind[args.get("kind")] += 1; continue
                if path.startswith("/authorities/") and s1 == s2 and without_benefit(untyped(b2)) == b1:
                    count["detail_benefit_kinds"] += 1; continue
                if path == "/stats" and {k: v for k, v in b1.items() if k not in GROWS} == {k: v for k, v in b2.items() if k not in GROWS}:
                    count["stats_counts"] += 1; continue
                if path == "/sources" and [r for r in b1 if r["source"] != "override"] == [r for r in b2 if r["source"] != "override"]:
                    count["sources_override_count"] += 1; continue
                count["unexpected"] += 1
                diff = sorted(k for k in set(b1) | set(b2) if b1.get(k) != b2.get(k)) if isinstance(b1, dict) else "body"
                unexpected.append({"path": path, "args": args, "keys": diff})
    finally:
        for p in (p1, p2): p.terminate(); p.wait(5)
    report = {"paths": len(paths), "classes": dict(count), "supervision_typed_by_kind": dict(per_kind), "unexpected": unexpected[:200]}
    if a.receipt: open(a.receipt, "w").write(json.dumps(report, ensure_ascii=False, indent=1) + "\n")
    print(json.dumps({k: v for k, v in report.items() if k != "unexpected"}, ensure_ascii=False))
    for u in unexpected[:15]: print("UNEXPECTED", u)
    sys.exit(1 if unexpected else 0)

if __name__ == "__main__":
    main()
