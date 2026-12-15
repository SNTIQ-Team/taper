"""Golden tests for status-aware competence (benefit kinds, request facts, routing, supervision types).

usage: check_benefits.py --binary target/release/sntiq-taper --db atlas.sqlite [--ba snapshots/ba/2026-06-11] [--write]
Each case in benefit_cases.json names a request and the expected key facts of the answer: status,
resolved_kind, the resolved office (name, legal form), candidate names, needs, supervisors with their type.
--ba also checks that every resolved Jobcenter carries the gE/zkT form of the BA register for its Kreis.
--write regenerates the expectations from the binary (review the diff before committing).
"""
import argparse, json, subprocess, sys, pathlib

HERE = pathlib.Path(__file__).parent

def ask(binary, db, url):
    out = subprocess.run([binary, "--db", db, "get", url], capture_output=True, text=True, check=True).stdout
    d = json.loads(out)
    return d[1] if isinstance(d, list) else d

def facts(b):
    r = b.get("resolved") or {}
    return {
        "status": b.get("status"),
        "resolved_kind": b.get("resolved_kind"),
        "resolved": r.get("name"),
        "legal_form": r.get("legal_form"),
        "candidates": sorted(c.get("name") for c in b.get("candidates", [])),
        "needs": b.get("needs"),
        "supervisory": sorted([c.get("name"), sorted({t["type"] for t in c.get("supervision_types", [])})] for c in b.get("supervisory", [])),
        "rules": [x["rule_id"] for x in (b.get("routing") or {}).get("rules", [])],
    }

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", required=True); ap.add_argument("--db", required=True)
    ap.add_argument("--ba"); ap.add_argument("--write", action="store_true")
    a = ap.parse_args()
    path = HERE / "benefit_cases.json"
    cases = json.loads(path.read_text())
    forms = {}
    if a.ba:
        t = {x["traeger_nr"]: x for x in map(json.loads, open(f"{a.ba}/traeger.jsonl"))}
        for z in map(json.loads, open(f"{a.ba}/zuordnung.jsonl")):
            forms.setdefault(z["kreis_ags"], set()).add(t[z["traeger_nr"]]["legal_form"])
        forms["06435014"] = {"gE"}  # Hanau (Kreis 06415 since 2026), filed under 06435 in this build
    ok = fail = 0
    for c in cases:
        b = ask(a.binary, a.db, c["url"])
        got = facts(b)
        if a.write:
            c["expect"] = got; continue
        bad = [k for k, v in c["expect"].items() if got.get(k) != v]
        if forms and got["resolved_kind"] == "sgb2_traeger" and got["status"] == "ok":
            ags = c["url"].split("ags=")[1][:8]
            want = forms.get(ags) or forms.get(ags[:5])
            if want and got["legal_form"] not in want:
                bad.append(f"legal_form {got['legal_form']} not in BA {want}")
        if bad:
            fail += 1
            print("FAIL", c["id"], c["url"])
            for k in bad:
                print("   ", k, "expected", c["expect"].get(k) if isinstance(k, str) and k in c["expect"] else "", "got", got.get(k) if isinstance(k, str) else "")
        else:
            ok += 1
    if a.write:
        path.write_text(json.dumps(cases, ensure_ascii=False, indent=1) + "\n"); print("written", len(cases)); return
    print(f"{ok}/{ok + fail} benefit cases pass")
    sys.exit(1 if fail else 0)

if __name__ == "__main__":
    main()
