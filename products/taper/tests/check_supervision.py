"""Check resolve/authority?kind=auslaenderbehoerde against tests/supervision_cases.json on a built register.

usage: check_supervision.py --binary target/release/sntiq-taper --db taper.sqlite
"""
import argparse, json, pathlib, subprocess, sys

def get(binary, db, url):
    out = subprocess.run([binary, "--db", db, "get", url], capture_output=True, text=True, check=True).stdout
    return json.loads(out)

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary", required=True); p.add_argument("--db", required=True)
    a = p.parse_args()
    cases = json.loads((pathlib.Path(__file__).parent / "supervision_cases.json").read_text())
    failures = []
    def answer(ags):
        return get(a.binary, a.db, f"/resolve/authority?ags={ags}&kind=auslaenderbehoerde")
    for c in cases["supervisory"]:
        body = answer(c["ags"]); sup = body.get("supervisory", [])
        want = c["expected"]
        got = [{k: s.get(k) for k in want} for s in sup]
        if got != [want]:
            failures.append((c["ags"], "supervisory", got, want)); continue
        rows = [x for x in body["assignments"] if x["function"] == "higher_level_or_supervisory"]
        if not rows or any(r["assignment_basis"] != "curated" or not str(r["evidence"][0]["source_url"]).startswith("https://")
                           or r["evidence"][0].get("review_status") != "current" for r in rows):
            failures.append((c["ags"], "supervisory assignment evidence", rows[:1], "curated, https source, review current"))
    for ags in cases["no_supervisor"]:
        sup = answer(ags).get("supervisory")
        if sup != []:
            failures.append((ags, "no_supervisor", sup, []))
    for c in cases["primary_cards"]:
        r = answer(c["ags"]).get("resolved") or {}
        if (r.get("street"), r.get("plz")) != (c["street"], c["plz"]):
            failures.append((c["ags"], "primary card", (r.get("street"), r.get("plz")), (c["street"], c["plz"])))
    for ags in cases["partial_without_primary"]:
        b = answer(ags)
        if (b["status"], b.get("reason"), b["resolved"]) != ("partial", "no_primary_assignment", None):
            failures.append((ags, "partial", b["status"], "partial"))
    for c in cases.get("primary_names", []):
        r = answer(c["ags"]).get("resolved") or {}
        if r.get("name") != c["name"]:
            failures.append((c["ags"], "primary name", r.get("name"), c["name"]))
    def exceptions(body, function):
        return [x for a in body["assignments"] if a["function"] == function for x in a["exceptions"]]
    for ags in cases.get("caveated_supervisors", []):
        ex = exceptions(answer(ags), "higher_level_or_supervisory")
        if not any("vor dem Versand prüfen" in x["text_de"] for x in ex):
            failures.append((ags, "supervisor caveat missing", ex, "a caveat on the supervisory assignment"))
    for ags in cases.get("uncaveated_supervisors", []):
        ex = exceptions(answer(ags), "higher_level_or_supervisory")
        if ex:
            failures.append((ags, "unexpected supervisor caveat", ex, []))
    for ags in cases.get("specialised_primary", []):
        b = answer(ags)
        if not any(c["source"] == "sntiq:specialised_unit" for c in b["caveats"]) or not exceptions(b, "primary_office"):
            failures.append((ags, "specialised-unit caveat missing", b.get("resolved", {}) and b["resolved"].get("name"), "caveat"))
    n = (len(cases["supervisory"]) + len(cases["no_supervisor"]) + len(cases["primary_cards"]) + len(cases["partial_without_primary"])
         + len(cases.get("primary_names", [])) + len(cases.get("caveated_supervisors", [])) + len(cases.get("uncaveated_supervisors", []))
         + len(cases.get("specialised_primary", [])))
    for f in failures:
        print("FAIL", json.dumps(f, ensure_ascii=False))
    print(f"{n - len(failures)}/{n} supervision checks passed")
    sys.exit(1 if failures else 0)

if __name__ == "__main__":
    main()
