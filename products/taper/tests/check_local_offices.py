"""The office of a place for registration, civil status, youth welfare, AsylbLG and Wohngeld on a built register.

usage: check_local_offices.py --binary target/release/sntiq-taper --db atlas.sqlite
Each case names a place (AGS, or AGS with a postcode in Berlin and Hamburg), the kind and the office: its name, whether
the law of the Land named it (a caveat with the norm) and, where known from the page of the office, its postcode.
No municipality may be left without an office of these kinds.
"""
import argparse, json, pathlib, sqlite3, sys
from check_benefits import ask
from reviewed_cases import CASES, REGISTRIES, has_refresh

KINDS = ("asylblg_behoerde", "standesamt", "jugendamt", "buergeramt", "wohngeldstelle")
EMPTY = """WITH active AS (SELECT c.level,c.area FROM competence c JOIN authority a ON a.id=c.authority_id WHERE c.kind=? AND c.rank=0 AND a.valid_to IS NULL)
 SELECT g.ags,g.name_simple FROM gemeinde g WHERE coalesce(g.kind,'') NOT LIKE '%(unbewohnt)%' AND g.ags NOT IN (SELECT area FROM active WHERE level='gemeinde')
 AND g.kreis_ags NOT IN (SELECT area FROM active WHERE level='kreis') AND substr(g.ags,1,2) NOT IN (SELECT area FROM active WHERE level='land')
 AND g.ags NOT IN (SELECT p.ags FROM gemeinde_plz p JOIN active a ON a.level='plz' AND a.area=p.plz)"""

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary", required=True); p.add_argument("--db", required=True)
    a = p.parse_args()
    failures = []
    refreshed = has_refresh(a.db)
    db = sqlite3.connect(f"file:{pathlib.Path(a.db).resolve()}?mode=ro", uri=True)
    for kind in KINDS:
        empty = db.execute(EMPTY, (kind,)).fetchall()
        if empty:
            failures.append((kind, "without an office", len(empty), empty[:5]))
    cases = json.loads((pathlib.Path(__file__).parent / "local_offices_cases.json").read_text())["cases"]
    for c in cases:
        if "plz" in c:
            b = ask(a.binary, a.db, f"/resolve/competence?place_id=place:ags:{c['ags']}&kind={c['kind']}&plz={c['plz']}")
        else:
            b = ask(a.binary, a.db, f"/resolve/authority?ags={c['ags']}&kind={c['kind']}")
        offices = [b["resolved"]] if b.get("resolved") else b.get("candidates") or []
        expected = c["offices"]
        postcode = c.get("postcode")
        if refreshed and (c["ags"], c["kind"]) == ("01051001", "asylblg_behoerde"):
            oe, name = CASES["01-kreis-asylblg_grund"]
            expected, postcode = [name], "25704"
            card = b.get("resolved") or {}
            if (card.get("external_ids", {}).get("pvog_oe") != oe or card.get("street") != "Roggenstraße 14"):
                failures.append((c["ags"], c["kind"], "wrong department in Meldorf"))
        if refreshed and c["kind"] == "standesamt" and c["ags"] in REGISTRIES:
            oe, name = REGISTRIES[c["ags"]]
            expected = [name]
            if (b.get("resolved") or {}).get("external_ids", {}).get("pvog_oe") != oe:
                failures.append((c["ags"], c["kind"], "expected PVOG department", oe))
        if refreshed and c["kind"] == "wohngeldstelle" and c["ags"] == "09176111":
            # SG 31 has two sites. The district's specific Wohngeld page names
            # only Gundekarstraße 3 and publishes the mailbox for this service.
            expected = ["Landratsamt Eichstätt - FB 311 - Soziale Leistungen (Standort 1)"]
            office = b.get("resolved") or {}
            if (office.get("external_ids", {}).get("pvog_oe") != "L100042.OE.314165_1"
                    or office.get("street") != "Gundekarstraße 3"
                    or (office.get("service_contact") or {}).get("email") != "wohngeld@lra-ei.bayern.de"):
                failures.append((c["ags"], c["kind"], "wrong housing contact in Eichstätt"))
        if [o["name"] for o in offices] != expected:
            failures.append((c["ags"], c["kind"], [o["name"] for o in offices], expected))
        if postcode and offices and offices[0].get("plz") != postcode:
            failures.append((c["ags"], c["kind"], offices[0].get("plz"), postcode))
        by_law = any("Ein Register nennt für diesen Ort keine Stelle" in v["text_de"] and "§" in v["text_de"] + "Art." for v in b.get("caveats", []))
        if by_law != c.get("by_law", False):
            failures.append((c["ags"], c["kind"], "named by the law", by_law))
    for f in failures:
        print("FAIL", json.dumps(f, ensure_ascii=False))
    n = len(cases) + len(KINDS)
    print(f"{n - len(failures)}/{n} local office checks passed")
    sys.exit(1 if failures else 0)

if __name__ == "__main__":
    main()
