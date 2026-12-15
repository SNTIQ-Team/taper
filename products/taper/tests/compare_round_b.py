"""Before/after comparison for round b (überörtliche Träger, reception bodies, districts, Wohngeld, Land
texts). Every Gemeinde (stride) × every office kind of the BEFORE register, all authority detail pages,
/stats /graph /sources. snapshot_id is ignored (the build lists two more source snapshots). Classes:
  identical / dashes_only   (dashes_only: equal after the builder's em/en dash rewrite)
  asylblg_abh_unit_removed  legacy AsylbLG answer lost only Ausländerbehörde units (register noise rule)
  qualifiers_only    equal after removing legal_basis/statutory_basis of assignments and caveats/warnings
                     (Land texts read, caveats replaced)
  intended:<kind>@<land>  a kind and Land this round changes on purpose (see INTENDED)
  detail_page        authority detail whose competence_summary or card (LFU name) changed
  counts             /stats, /sources, /graph (new cards, rows)
  unexpected         anything else (exit 1)
usage: compare_round_b.py --before-binary B0 --before X --after-binary B1 --after Y [--stride 3] [--receipt out.json]"""
import argparse, json, sqlite3, sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import requests
from compare_answers import serve

COURTS = {"amtsgericht", "landgericht", "oberlandesgericht", "oberstes_landesgericht", "bundesgericht", "verfassungsgericht",
          "sozialgericht", "landessozialgericht", "verwaltungsgericht", "oberverwaltungsgericht", "arbeitsgericht",
          "landesarbeitsgericht", "finanzgericht", "eu_court", "staatsanwaltschaft", "generalstaatsanwaltschaft"}
SGB12 = {"sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"}
ASYL = {"asylblg_grund", "asylblg_analog", "asylblg_aufnahme", "asylblg_behoerde"}
def intended(kind, ags):
    land = ags[:2]
    if kind == "sgb12_ueberortlich": return True                                   # new rows everywhere
    if ags in ("11000000", "02000000") and kind in SGB12 | ASYL | {"sgb2_traeger", "wohngeldstelle", "sozialamt"}: return True  # district model, LFU
    if kind == "asylblg_aufnahme" and land in ("01", "10", "13", "12", "03", "04", "15"): return True  # reception bodies
    if kind == "wohngeldstelle": return True                                       # PVOG Wohngeld harvest
    return False
import re
def dashless(v):
    """the builder's rewrite of em/en dashes (ingest::dashless_text), applied to the BEFORE answer"""
    if isinstance(v, str):
        v = re.sub(r"\s+—\s+(\w)", lambda m: ". " + m.group(1).upper(), v)
        return v.replace(" – ", " - ").replace("—", "-").replace("–", "-")
    if isinstance(v, list): return [dashless(x) for x in v]
    if isinstance(v, dict): return {k: dashless(x) for k, x in v.items()}
    return v
def canon(v):
    """both sides: punctuation around rewritten dashes is not a difference (register names now read
    "Arbeit: Gebietsstruktur", names "X - Y", name_norm keeps the hyphen)"""
    if isinstance(v, str):
        return re.sub(r"\s+", " ", re.sub(r"[—–:.\-]", " ", v)).strip()
    if isinstance(v, list): return [canon(x) for x in v]
    if isinstance(v, dict): return {k: canon(x) for k, x in v.items() if not (k == "address_match" and x is None)}  # new field, null outside Berlin/Hamburg
    return v
def offices(b):
    return {c.get("id") for c in ([b.get("resolved")] if b.get("resolved") else []) + (b.get("candidates") or [])}
def strip(b):
    if not isinstance(b, dict): return b
    b = json.loads(json.dumps(b)); b.pop("snapshot_id", None)
    for k in ("caveats", "inactive_caveats", "warnings", "critical_warning", "searched"): b.pop(k, None)
    for a in b.get("assignments", []) or []:
        for k in ("legal_basis", "statutory_basis", "exceptions"): a.pop(k, None)
    return b
def main():
    ap = argparse.ArgumentParser(description=__doc__)
    for k in ("before-binary", "before", "after-binary", "after"): ap.add_argument("--" + k, required=True)
    ap.add_argument("--stride", type=int, default=3); ap.add_argument("--receipt")
    a = ap.parse_args()
    with sqlite3.connect(f"file:{a.before}?immutable=1", uri=True) as c:
        ags = [r[0] for r in c.execute("SELECT ags FROM gemeinde ORDER BY ags")]
        kinds = [r[0] for r in c.execute("SELECT kind FROM authority_kind ORDER BY kind") if r[0] not in COURTS]
        ids = [r[0] for r in c.execute("SELECT id FROM authority ORDER BY id")]
    must = {"11000000", "02000000", "09162000", "05111000", "15085135"}
    paths = [("/resolve/authority", {"ags": g, "kind": k}) for i, g in enumerate(ags) if i % a.stride == 0 or g in must for k in kinds]
    paths += [(f"/authorities/{i}", {}) for i in ids] + [("/stats", {}), ("/graph", {"v": "5"}), ("/sources", {}), ("/matters", {})]
    p1, o1 = serve(a.before_binary, a.before); p2, o2 = serve(a.after_binary, a.after)
    s = requests.Session()
    def pair(pa):
        path, args = pa
        x = s.get(o1 + path, params=args, timeout=120); y = s.get(o2 + path, params=args, timeout=120)
        return path, args, x.status_code, x.json(), y.status_code, y.json()
    count, unexpected = Counter(), []
    try:
        with ThreadPoolExecutor(4) as pool:
            for path, args, s1, b1, s2, b2 in pool.map(pair, paths):
                raw1 = b1
                b1 = dashless(b1)
                n1 = dict(b1, snapshot_id=None) if isinstance(b1, dict) else b1
                n2 = dict(b2, snapshot_id=None) if isinstance(b2, dict) else b2
                if (s1, n1) == (s2, n2): count["identical" if raw1 == b1 else "dashes_only"] += 1; continue
                if s1 == s2 and canon(n1) == canon(n2): count["dashes_only"] += 1; continue
                b1, b2 = canon(b1), canon(b2)
                if s1 == s2 and strip(b1) == strip(b2): count["qualifiers_only"] += 1; continue
                k, g = args.get("kind"), args.get("ags", "")
                if k in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog") and isinstance(b2, dict) and offices(b2) <= offices(b1) and offices(b2) != offices(b1):
                    count["asylblg_abh_unit_removed"] += 1; continue
                if k and intended(k, g): count[f"intended:{k}@{g[:2]}"] += 1; continue
                if path.startswith("/authorities/"):
                    d1, d2 = strip(b1), strip(b2)
                    for d in (d1, d2):
                        for f in ("competence_summary", "name", "name_norm", "plz", "postal_address", "related", "related_incoming"): d.pop(f, None) if isinstance(d, dict) else None
                    if d1 == d2: count["detail_page"] += 1; continue
                if path in ("/stats", "/graph", "/sources"): count["counts"] += 1; continue
                count["unexpected"] += 1
                unexpected.append({"path": path, "args": args, "keys": sorted(x for x in set(b1) | set(b2) if b1.get(x) != b2.get(x)) if isinstance(b1, dict) else "body"})
    finally:
        for p in (p1, p2): p.terminate(); p.wait(5)
    rep = {"paths": len(paths), "classes": dict(sorted(count.items())), "unexpected": unexpected[:20000]}
    if a.receipt: open(a.receipt, "w").write(json.dumps(rep, ensure_ascii=False, indent=1) + "\n")
    print(json.dumps({k: v for k, v in rep.items() if k != "unexpected"}, ensure_ascii=False))
    for u in unexpected[:20]: print("UNEXPECTED", u)
    sys.exit(1 if unexpected else 0)
if __name__ == "__main__":
    main()
