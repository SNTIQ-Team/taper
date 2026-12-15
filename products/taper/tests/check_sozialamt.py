"""Regression checks for kind=sozialamt on a built register.

* Ingolstadt resolves to the Amt für Soziales, not the housing office below it.
* In Bavaria the Regierung of the Bezirk is shown as supervisor (Rechtsaufsicht, Art. 80 AGSG).
* Where a BayernPortal department name is not strong evidence of the SGB XII office, the register's
  office stays a candidate (Ebersberg, Dingolfing-Landau, Dachau).
* No BayernPortal department that only names housing, youth-welfare "Soziale Dienste" or the
  "Soziale Stadt" programme answers as a Sozialamt (PVOG register observations are not judged here:
  a register entry such as "Amt für soziale Angelegenheiten und Wohnungswesen" is a real Sozialamt).

usage: check_sozialamt.py --binary target/release/sntiq-taper --db taper.sqlite
"""
import argparse, json, re, sqlite3, subprocess, sys

WRONG = re.compile(r"(?i)wohnungswesen|wohnungsamt|wohnberechtigung|soziale stadt|soziale dienste|jugendamt")
STRONG = re.compile(r"(?i)sozialamt|amt für soziales|sozialhilfe|grundsicherung|sgb xii|wirtschaftliche hilfen|soziale sicherung|soziale leistungen")
CASES = [
    ("09161000", {"resolved": "Stadt Ingolstadt - Amt für Soziales", "supervisory": "Regierung von Oberbayern"}),
    ("09471145", {"supervisory": "Regierung von Oberfranken"}),
    ("09761000", {"supervisory": "Regierung von Schwaben"}),
    ("05315000", {"supervisory": None}),  # outside Bavaria no supervisor is recorded yet
    ("09175115", {"candidates_include": "Landratsamt Ebersberg"}),
    ("09279112", {"candidates_include": "Landratsamt Dingolfing-Landau"}),
    ("09174115", {"candidates_include": "Landratsamt Dachau"}),
]

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary", required=True); p.add_argument("--db", required=True)
    a = p.parse_args()
    fails = []
    for ags, want in CASES:
        b = json.loads(subprocess.run([a.binary, "--db", a.db, "get", f"/resolve/authority?ags={ags}&kind=sozialamt"],
                                      capture_output=True, text=True, check=True).stdout)
        names = [c["name"] for c in b.get("candidates", [])] + ([b["resolved"]["name"]] if b.get("resolved") else [])
        if "resolved" in want and (b.get("resolved") or {}).get("name") != want["resolved"]:
            fails.append((ags, want, names))
        if "candidates_include" in want and want["candidates_include"] not in names:
            fails.append((ags, want, names))
        if "supervisory" in want:
            sup = [x["name"] for x in b.get("supervisory", [])]
            if sup != ([want["supervisory"]] if want["supervisory"] else []):
                fails.append((ags, want, sup))
        if any(WRONG.search(n) and not STRONG.search(n) for n in names):
            fails.append((ags, "wrong unit", names))
    c = sqlite3.connect(f"file:{a.db}?immutable=1", uri=True)
    rows = c.execute("""SELECT DISTINCT a.name FROM competence x JOIN authority a ON a.id=x.authority_id
                        WHERE x.kind='sozialamt' AND x.rank=0 AND a.valid_to IS NULL
                          AND x.derivation LIKE 'bayernportal_department_name_classification%'""").fetchall()
    bad = sorted(n for (n,) in rows if WRONG.search(n) and not STRONG.search(n))
    if bad:
        fails.append(("register", "units answering as Sozialamt", bad[:20]))
    for f in fails: print("FAIL", json.dumps(f, ensure_ascii=False))
    failed = len({f[0] for f in fails})
    print(f"{len(CASES) + 1 - failed}/{len(CASES) + 1} sozialamt checks passed")
    sys.exit(1 if fails else 0)

if __name__ == "__main__":
    main()
