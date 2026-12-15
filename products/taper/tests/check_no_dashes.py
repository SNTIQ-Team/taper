"""No served text contains an em dash or en dash (owner's rule for site copy; Chamfer shows caveats
verbatim). Checks (1) every TEXT column of the register, (2) the answers to every golden benefit case,
the capabilities and a sample of authority detail pages, string by string.
usage: check_no_dashes.py --binary target/release/sntiq-taper --db atlas.sqlite"""
import argparse, json, sqlite3, subprocess, sys, pathlib
DASH = ("—", "–")
def strings(v, path="$"):
    if isinstance(v, str):
        yield path, v
    elif isinstance(v, dict):
        for k, x in v.items(): yield from strings(x, f"{path}.{k}")
    elif isinstance(v, list):
        for i, x in enumerate(v): yield from strings(x, f"{path}[{i}]")
def main():
    ap = argparse.ArgumentParser(description=__doc__); ap.add_argument("--binary", required=True); ap.add_argument("--db", required=True)
    a = ap.parse_args(); bad = []
    db = sqlite3.connect(f"file:{a.db}?immutable=1", uri=True)
    skip = {"place_fts", "place_fts_data", "place_fts_idx", "place_fts_docsize", "place_fts_config"}
    for (t,) in db.execute("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'"):
        if t in skip: continue
        for c in db.execute(f"PRAGMA table_info({t})"):
            n = db.execute(f"SELECT count(*) FROM {t} WHERE CAST({c[1]} AS TEXT) LIKE '%—%' OR CAST({c[1]} AS TEXT) LIKE '%–%'").fetchone()[0]
            if n: bad.append(f"table {t}.{c[1]}: {n} rows")
    urls = [x["url"] for x in json.loads((pathlib.Path(__file__).parent / "benefit_cases.json").read_text())]
    urls += ["/capabilities"] + [f"/authorities/{i}" for (i,) in db.execute("SELECT id FROM authority ORDER BY id DESC LIMIT 200")]
    for u in urls:
        out = json.loads(subprocess.run([a.binary, "--db", a.db, "get", u], capture_output=True, text=True, check=True).stdout)
        for p, s in strings(out):
            if any(d in s for d in DASH): bad.append(f"{u} {p}: {s[:80]}")
    for b in bad[:30]: print("DASH", b)
    print(f"{len(urls)} answers and all register text columns checked: {len(bad)} with an em/en dash")
    sys.exit(1 if bad else 0)
if __name__ == "__main__":
    main()
