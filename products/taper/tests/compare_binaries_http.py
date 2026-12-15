"""Two running Taper servers on the same database must answer identically: every n-th Gemeinde
for the office kinds clients ask for, court chains for every n-th court-register place and every
matter, and the authority detail pages those answers name. Standard library only.
usage: compare_binaries_http.py --db atlas.db --a http://127.0.0.1:8011 --b http://127.0.0.1:8013 [--stride 25]"""
import argparse, json, re, sqlite3, sys
from urllib.request import urlopen
from urllib.error import HTTPError
from urllib.parse import urlencode

def get(origin, path):
    try:
        with urlopen(origin + path, timeout=60) as r:
            return r.status, json.loads(r.read())
    except HTTPError as e:
        return e.code, json.loads(e.read())

ap = argparse.ArgumentParser(); ap.add_argument("--db", required=True); ap.add_argument("--a", required=True); ap.add_argument("--b", required=True)
ap.add_argument("--stride", type=int, default=25); a = ap.parse_args()
conn = sqlite3.connect(f"file:{a.db}?mode=ro", uri=True)
ags = [r[0] for r in conn.execute("SELECT ags FROM gemeinde ORDER BY ags")][::a.stride]
places = conn.execute("SELECT plz, ortk FROM jz_place ORDER BY plz, ortk").fetchall()[::a.stride * 3]
matters = [r[0] for r in conn.execute("SELECT code FROM matter")]
kinds = ["auslaenderbehoerde", "sozialamt", "asylblg_behoerde", "jobcenter", "jugendamt", "wohngeldstelle", "standesamt", "sgb2_traeger"]
paths = [f"/taper/resolve/authority?{urlencode({'ags': g, 'kind': k})}" for g in ags for k in kinds]
paths += [f"/taper/resolve/court?{urlencode({'plz': p, 'ortk': o, 'matter': m})}" for p, o in places for m in matters]
same = diff = 0; ids = set(); bad = []
for path in paths:
    x, y = get(a.a, path), get(a.b, path)
    if x == y: same += 1
    else:
        diff += 1; bad.append(path)
    if path.startswith("/taper/resolve/authority"):
        ids.update(int(m) for m in re.findall(r'"id": ?(\d+)', json.dumps(x[1])))
detail = [f"/taper/authorities/{n}" for n in sorted(ids)[::5]]
for path in detail:
    if get(a.a, path) == get(a.b, path): same += 1
    else: diff += 1; bad.append(path)
print(json.dumps({"requests": same + diff, "identical": same, "different": diff, "examples": bad[:10]}))
sys.exit(1 if diff else 0)
