"""Serve two registers built from the same snapshots at the same --built-at (before/after a change of
reviewed entries) and compare complete JSON answers.

Every Gemeinde is asked for kind=auslaenderbehoerde; the only differences allowed there are the new
supervisory bodies (supervisory[], their assignments/evidence, the searched competence count) and, where
no primary office is recorded, the status moving from not_found_in_searched_scope to partial. Every
--stride-th Gemeinde is asked for the other office kinds, and the court, place, court-register and
authority-detail paths of compare_http.py are asked too: those answers must be byte-identical.

usage: compare_answers.py --binary B --before before.sqlite --after after.sqlite [--stride 7] [--receipt out.json]
"""
import argparse, hashlib, json, socket, sqlite3, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor
import requests

KINDS = ["jobcenter", "sozialamt", "asylblg_behoerde", "standesamt", "jugendamt", "wohngeldstelle",
         "buergeramt", "gewerbeamt", "bamf", "bundespolizei", "familienkasse", "arbeitsagentur"]

def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0)); return s.getsockname()[1]

def serve(binary, db):
    p = port(); proc = subprocess.Popen([binary, "--db", db, "serve", "--port", str(p)], stdout=subprocess.DEVNULL)
    origin = f"http://127.0.0.1:{p}/taper"  # Taper routes live under /taper on the platform server
    for _ in range(300):
        try:
            if requests.get(origin + "/health", timeout=.3).ok: return proc, origin
        except requests.ConnectionError: time.sleep(.02)
    raise RuntimeError("server did not start")

def without_new(body, new_ids):
    """The answer as it would be without the supervisory rows of the authorities in new_ids."""
    b = json.loads(json.dumps(body))
    added = [a for a in b.get("assignments", []) if a.get("authority_id") in new_ids]
    b["assignments"] = [a for a in b.get("assignments", []) if a.get("authority_id") not in new_ids]
    b["evidence"] = [e for e in b.get("evidence", []) if e.get("record_locator", {}).get("authority_id") not in new_ids]
    b["supervisory"] = [s for s in b.get("supervisory", []) if s.get("id") not in new_ids]
    for s in b.get("searched", []):
        if str(s.get("source", "")).startswith("competence"): s["count"] -= len(added)
    if b.get("status") == "partial" and b.get("reason") == "no_primary_assignment" and not b["supervisory"]:
        # with nothing recorded, the answer without the new rows is not_found
        b["status"] = "not_found_in_searched_scope"; del b["reason"]
        b["warnings"] = [w if w != "only higher-level/supervisory bodies are known for this municipality and kind"
                         else f"no {b['kind']} is recorded for this municipality" for w in b["warnings"]]
    return b

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", required=True); ap.add_argument("--before", required=True); ap.add_argument("--after", required=True)
    ap.add_argument("--stride", type=int, default=7); ap.add_argument("--receipt")
    ap.add_argument("--kind", default="auslaenderbehoerde", help="the kind whose answers gain supervisory bodies")
    a = ap.parse_args()
    with sqlite3.connect(f"file:{a.before}?immutable=1", uri=True) as c:
        ags = [r[0] for r in c.execute("SELECT ags FROM gemeinde ORDER BY ags")]
        ids = [r[0] for r in c.execute("SELECT id FROM authority ORDER BY id")]
        plz = [r[0] for r in c.execute("SELECT DISTINCT plz FROM jz_place ORDER BY plz")]
        courts = [r[0] for r in c.execute("SELECT court_id FROM court ORDER BY court_id")]
    sup = "SELECT DISTINCT authority_id FROM competence WHERE kind=? AND rank>0"
    with sqlite3.connect(f"file:{a.before}?immutable=1", uri=True) as c:
        had = {r[0] for r in c.execute(sup, (a.kind,))}
    with sqlite3.connect(f"file:{a.after}?immutable=1", uri=True) as c:
        added = {r[0] for r in c.execute("SELECT id FROM authority WHERE id > ?", (max(ids),))}
        # supervisory bodies the change adds for this kind (new rows, or existing rows given the kind)
        new_ids = {r[0] for r in c.execute(sup, (a.kind,))} - had
    p1, before = serve(a.binary, a.before); p2, after = serve(a.binary, a.after)
    others = [k for k in KINDS + ["auslaenderbehoerde"] if k != a.kind]
    exact = [("/resolve/authority", {"ags": g, "kind": k}) for i, g in enumerate(ags) if i % a.stride == 0 for k in others]
    exact += [("/resolve/court", {"plz": z, "matter": m}) for i, z in enumerate(plz) if i % (a.stride * 3) == 0 for m in ("zivil", "verwaltung", "sozial")]
    exact += [(f"/authorities/{i}", {}) for i in ids[:: a.stride]]
    exact += [(f"/courts/{c}", {}) for c in courts[:: a.stride]]
    exact += [("/resolve/place", {"q": q, "purpose": p}) for q in ["München", "80331 München", "Saarlouis", "Bremen", "Neustadt"] for p in ("authority", "court")]
    exact += [("/matters", {}), ("/courts", {"q": "OLG München"}), ("/courts/mapping", {"limit": 6})]
    abh = [("/resolve/authority", {"ags": g, "kind": a.kind}) for g in ags]
    session = requests.Session()
    def pair(path_args):
        path, args = path_args
        x = session.get(before + path, params=args, timeout=30); y = session.get(after + path, params=args, timeout=30)
        return path, args, x.status_code, x.json(), y.status_code, y.json()
    failures, changed, receipt = [], {"supervisory_added": 0, "not_found_to_partial": 0}, []
    try:
        with ThreadPoolExecutor(4) as pool:
            for path, args, s1, b1, s2, b2 in pool.map(pair, exact):
                if (s1, b1) != (s2, b2): failures.append(("exact", path, args))
                receipt.append(hashlib.sha256(json.dumps(b2, sort_keys=True, ensure_ascii=False).encode()).hexdigest())
            for path, args, s1, b1, s2, b2 in pool.map(pair, abh):
                # not_found answers carry HTTP 404; the same place answered "partial" (only a supervisor known) is a 200
                moved = b1.get("status") == "not_found_in_searched_scope" and b2.get("status") == "partial"
                if (s1 != s2 and not (moved and (s1, s2) == (404, 200))) or without_new(b2, new_ids) != b1:
                    failures.append((a.kind, path, args, s1, s2)); continue
                if b2.get("supervisory"): changed["supervisory_added"] += 1
                if b1["status"] != b2["status"]: changed["not_found_to_partial"] += 1
                receipt.append(hashlib.sha256(json.dumps(b2, sort_keys=True, ensure_ascii=False).encode()).hexdigest())
    finally:
        for p in (p1, p2): p.terminate(); p.wait(5)
    report = {"kind": a.kind, "exact_paths": len(exact), "supervised_kind_paths": len(abh), "new_authorities": len(added), "new_supervisors_for_kind": len(new_ids),
              "changes": changed, "failures": failures[:50], "failure_count": len(failures),
              "answers_sha256": hashlib.sha256("".join(receipt).encode()).hexdigest()}
    if a.receipt: open(a.receipt, "w").write(json.dumps(report, ensure_ascii=False, indent=1) + "\n")
    print(json.dumps({k: v for k, v in report.items() if k != "failures"}, ensure_ascii=False))
    for f in failures[:20]: print("FAIL", f)
    sys.exit(1 if failures else 0)

if __name__ == "__main__":
    main()
