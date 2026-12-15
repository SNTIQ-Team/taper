#!/usr/bin/env python3
"""Generate src/ingest/benefits.json: benefit kinds, routing rules, Land rules and typed supervision.

Inputs (all read-only):
  --db        a register built from the same snapshots (kreis/gemeinde lists, existing cards)
  --agreed    sozialamt-asylblg-agreed.json: the 59 supervision records both research runs agree on
  --zkt1/2    the two research runs' zkt.json (cross-checked against the BA register in the snapshot)
  --ba        the BA snapshot directory (traeger.jsonl, zuordnung.jsonl)
  --verified  JSONL receipts of the provisions read for this build (law/verify.jsonl, law/fed.jsonl)

What goes in (see REPORT.md of taper-competence): only rules both runs state AND whose decisive norm
text was read (legal_basis[].verified = true), or, where the Land text could not be read, the rule
both runs agree on with verified = false and a Land caveat saying so ("caveated candidate").
"""
import argparse, json, pathlib, re, sqlite3, sys
from collections import defaultdict

READ_ON = "2026-12-02"
REVIEW = "2027-06-30"
ASYL = ["asylum_seeker", "duldung", "ausreisepflichtig", "other_asylblg"]
RECOG = ["recognised", "residence_title_24"]
LAND = {"01": "SH", "02": "HH", "03": "NI", "04": "HB", "05": "NW", "06": "HE", "07": "RP", "08": "BW",
        "09": "BY", "10": "SL", "11": "BE", "12": "BB", "13": "MV", "14": "SN", "15": "ST", "16": "TH"}
CODE = {v: k for k, v in LAND.items()}


def dashless(v):
    """Served text carries no em or en dash (owner's rule for site copy): " — x" starts a new sentence,
    " – " becomes " - ", a dash in a range becomes a hyphen. Applied to every string written."""
    if isinstance(v, str):
        v = re.sub(r"\s+—\s+(\w)", lambda m: ". " + m.group(1).upper(), v)
        return v.replace(" – ", " - ").replace("—", "-").replace("–", "-")
    if isinstance(v, list):
        return [dashless(x) for x in v]
    if isinstance(v, dict):
        return {k: (x if k == "match" else dashless(x)) for k, x in v.items()}  # matches use register names
    return v


def gii(norm, url):
    return {"norm": norm, "url": url}


def main():
    ap = argparse.ArgumentParser()
    for k in ("db", "agreed", "zkt1", "zkt2", "ba", "out"):
        ap.add_argument("--" + k, required=True)
    ap.add_argument("--verified", action="append", default=[])
    ap.add_argument("--round-b", action="store_true")
    a = ap.parse_args()
    receipts = {}
    for path in a.verified:
        for line in open(path):
            r = json.loads(line)
            if r.get("status") in ("ok", "temporally_unresolved") and (r.get("found") is None or all(r["found"].values())):
                receipts[r["id"]] = r
            elif r.get("status") in ("ok", "temporally_unresolved") and r.get("text"):
                receipts.setdefault(r["id"], r)

    def basis(norm, rid=None, url=None, version=None, verified=None):
        """A legal-basis item; verified only if the provision was read for this build."""
        r = receipts.get(rid) if rid else None
        item = {"norm": norm, "url": url, "version": version, "read_on": READ_ON, "verified": False}
        if r:
            ev = (r.get("evidence") or [{}])
            item["url"] = item["url"] or r.get("provision_url") or (r.get("version") or {}).get("url")
            item["version"] = item["version"] or (r.get("version") or {}).get("version_id") or "; ".join(r.get("notes") or [])[:200] or None
            sha = (r.get("version") or {}).get("text_sha256") or next((e.get("sha256") for e in ev if e.get("served_from") == "live"), None) or (ev[0].get("sha256") if ev else None)
            item["text_sha256"] = sha
            item["verified"] = True if verified is None else verified
        return item

    db = sqlite3.connect(f"file:{a.db}?immutable=1", uri=True)
    db.row_factory = sqlite3.Row
    kreise = {r["ags"]: dict(r) for r in db.execute("SELECT ags, name, kind FROM kreis")}

    def card_id(name, kind=None):
        q = "SELECT id FROM authority WHERE valid_to IS NULL AND name = ?" + (" AND kind = ?" if kind else "")
        r = db.execute(q, (name, kind) if kind else (name,)).fetchone()
        return r["id"] if r else None

    out = {"date": READ_ON, "kinds": [], "routes": [], "derive": [], "authorities": {}, "remove": [], "rows": [],
           "supervision_types": [], "caveats": []}

    # ------------------------------------------------------------------ kinds
    P36 = {"text_de": "Örtlich zuständig ist der Träger, in dessen Gebiet die erwerbsfähige leistungsberechtigte Person ihren gewöhnlichen Aufenthalt hat; bei einer Wohnsitzregelung nach § 12a AufenthG der Träger des zugewiesenen Ortes. Für die AGS den gewöhnlichen Aufenthalt übergeben.",
           "legal_basis": [basis("§ 36 Abs. 1 und 2 SGB II", "sgb2-36")]}
    P98 = {"text_de": "Örtlich zuständig ist der Träger, in dessen Bereich sich die Person tatsächlich aufhält. Bei stationären Leistungen ist es der Träger des gewöhnlichen Aufenthalts bei der Aufnahme in die Einrichtung oder in den zwei Monaten davor: dann die AGS dieses früheren Wohnorts übergeben, nicht die der Einrichtung.",
           "legal_basis": [basis("§ 98 Abs. 1 und 2 SGB XII", "sgb12-98")]}
    P46b = {"text_de": "Für die Grundsicherung im Alter und bei Erwerbsminderung bestimmt das Landesrecht den Träger (§ 46b SGB XII); gewöhnlicher Aufenthalt im Inland ist Anspruchsvoraussetzung (§ 41 SGB XII). Für die AGS den gewöhnlichen Aufenthalt übergeben; bei stationärer Unterbringung gilt nach § 46b Abs. 3 die Regel des § 98 Abs. 2.",
            "legal_basis": [basis("§ 46b SGB XII", "sgb12-46b"), basis("§ 41 SGB XII", "sgb12-41")]}
    P10a = {"text_de": "Örtlich zuständig ist die Behörde des Bereichs, dem die Person nach dem Asylgesetz oder Aufenthaltsgesetz verteilt oder zugewiesen ist; sonst die Behörde des tatsächlichen Aufenthalts. Für die AGS den Ort der Verteilung/Zuweisung übergeben (bei Landesaufnahme den Ort der Einrichtung).",
            "legal_basis": [basis("§ 10a Abs. 1 AsylbLG", "asylblg-10a")]}
    kinds = [
        ("sgb2_traeger", "Träger der Grundsicherung für Arbeitsuchende (Jobcenter: gemeinsame Einrichtung oder zugelassener kommunaler Träger)", "existenz", False, {"ewf": True}, P36),
        ("sgb12_kap3_ortlich", "Örtlicher Träger der Sozialhilfe – Hilfe zum Lebensunterhalt (3. Kapitel SGB XII)", "existenz", False, {"ewf": False, "chapter_group": "3"}, P98),
        ("sgb12_kap4", "Träger der Grundsicherung im Alter und bei Erwerbsminderung (4. Kapitel SGB XII)", "existenz", False, {"ewf": False, "chapter_group": "4"}, P46b),
        ("sgb12_kap5_9_ortlich", "Örtlicher Träger der Sozialhilfe – Hilfen nach dem 5. bis 9. Kapitel SGB XII", "existenz", False, {"chapter_group": "5_9"}, P98),
        ("sgb12_ueberortlich", "Überörtlicher Träger der Sozialhilfe", "existenz", False, None, P98),
        ("asylblg_grund", "Leistungsbehörde nach dem AsylbLG – Grundleistungen nach Verteilung (§ 3 AsylbLG)", "asylblg", False, {"phase": "distributed"}, P10a),
        ("asylblg_analog", "Leistungsbehörde nach dem AsylbLG – Analogleistungen (§ 2 AsylbLG, nach 36 Monaten)", "asylblg", False, {"phase": "distributed", "months_of_stay": 36}, P10a),
        ("asylblg_aufnahme", "Leistungsbehörde nach dem AsylbLG während der Landesaufnahme", "asylblg", False, {"phase": "land_aufnahme"}, P10a),
        ("sozialamt", "Sozialamt", "existenz", True, {"ewf": False}, P98),
        ("asylblg_behoerde", "Leistungsbehörde nach AsylbLG", "asylblg", True, None, P10a),
    ]
    for k, label, fam, alias, implied, place in kinds:
        out["kinds"].append({"kind": k, "label_de": label, "family": fam, "alias": alias, "implied": implied, "place_rule": place})

    # ------------------------------------------------------------------ routes (federal law, verified)
    B = {
        "1-3": basis("§ 1 Abs. 3 Satz 1 AsylbLG", "asylblg-1-3"),
        "1-1": basis("§ 1 Abs. 1 AsylbLG", "asylblg-1-3"),
        "2": basis("§ 2 Abs. 1 AsylbLG", "asylblg-2-1"),
        "7": basis("§ 7 Abs. 1 SGB II", "sgb2-7"),
        "7a": basis("§ 7a SGB II", "sgb2-7a"),
        "21": basis("§ 21 Satz 1 SGB XII", "sgb12-21", verified=True),
        "23": basis("§ 23 Abs. 2, 3 und 3a SGB XII", "sgb12-23"),
        "41": basis("§ 41 Abs. 2 und 3 SGB XII", "sgb12-41", verified=True),
        "97": basis("§ 97 Abs. 1 SGB XII", "sgb12-97"),
        "10a": basis("§ 10a Abs. 1 AsylbLG", "asylblg-10a"),
    }
    R = []
    def route(family, seq, rid, cond, text, lb, to_kinds=None, to_family=None, optional=None, sets=None):
        R.append({"family": family, "seq": seq, "rule_id": rid, "conditions": cond, "to_kinds": to_kinds, "to_family": to_family,
                  "optional": optional, "sets": sets, "text_de": text, "legal_basis": lb})
    U = ["sgb12_ueberortlich"]
    route("existenz", 10, "existenz-asylblg-status", {"status": ASYL}, "Leistungsberechtigte nach § 1 AsylbLG erhalten weder Grundsicherung für Arbeitsuchende noch Sozialhilfe; zuständig ist die AsylbLG-Leistungsbehörde.", [B["7"], B["23"]], to_family="asylblg", optional=["status"])
    route("existenz", 20, "existenz-recognised-same-month", {"status": RECOG, "months_since_status": {"lt": 1}}, "Im Monat der Anerkennung bzw. der Titelerteilung bleibt die AsylbLG-Leistungsbehörde zuständig: die Leistungsberechtigung nach dem AsylbLG endet erst mit Ablauf dieses Monats.", [B["1-3"]], to_family="asylblg", optional=["status"])
    route("existenz", 30, "existenz-eu-excluded", {"status": "eu_excluded"}, "Vom SGB II ausgeschlossene Unionsbürger: Überbrückungsleistungen beim Träger der Sozialhilfe.", [B["7"], B["23"]], to_kinds=["sgb12_kap3_ortlich"], optional=["status"], sets={"chapter_group": "3", "benefit_chapter": 3})
    route("existenz", 40, "existenz-chapter-5-9", {"chapter_group": "5_9"}, "Hilfen nach dem 5. bis 9. Kapitel SGB XII: örtlicher Träger, soweit nicht der überörtliche Träger sachlich zuständig ist.", [B["97"]], to_kinds=U + ["sgb12_kap5_9_ortlich"], optional=["chapter_group"])
    route("existenz", 50, "existenz-age-limit", {"age_limit_reached": True}, "Mit Erreichen der Altersgrenze endet der Anspruch auf Grundsicherung für Arbeitsuchende; Grundsicherung im Alter nach dem 4. Kapitel SGB XII.", [B["7"], B["7a"], B["41"]], to_kinds=U + ["sgb12_kap4"], optional=["age_limit_reached"], sets={"chapter_group": "4", "ewf": False, "benefit_chapter": 4})
    route("existenz", 60, "existenz-ewf", {"ewf": True}, "Erwerbsfähige Leistungsberechtigte (15 Jahre bis zur Altersgrenze, erwerbsfähig): Grundsicherung für Arbeitsuchende beim Jobcenter; keine Hilfe zum Lebensunterhalt nach dem SGB XII.", [B["7"], B["21"]], to_kinds=["sgb2_traeger"])
    route("existenz", 70, "existenz-chapter-4", {"ewf": False, "chapter_group": "4"}, "Nicht erwerbsfähig, Altersgrenze erreicht oder dauerhaft voll erwerbsgemindert ab 18: Grundsicherung im Alter und bei Erwerbsminderung.", [B["41"]], to_kinds=U + ["sgb12_kap4"], sets={"benefit_chapter": 4})
    route("existenz", 80, "existenz-chapter-3", {"ewf": False, "chapter_group": "3"}, "Nicht erwerbsfähig ohne Anspruch nach dem 4. Kapitel: Hilfe zum Lebensunterhalt.", [B["21"]], to_kinds=U + ["sgb12_kap3_ortlich"], sets={"benefit_chapter": 3})
    route("asylblg", 10, "asylblg-not-entitled", {"status": ["resident", "eu_excluded"]}, "Keine Leistungsberechtigung nach § 1 AsylbLG: Existenzsicherung nach SGB II oder SGB XII.", [B["1-1"]], to_family="existenz", optional=["status"])
    route("asylblg", 20, "asylblg-rechtskreiswechsel", {"status": RECOG, "months_since_status": {"gte": 1}}, "Rechtskreiswechsel: nach Anerkennung bzw. Titelerteilung endet die AsylbLG-Berechtigung mit Ablauf des Monats; ab dem Folgemonat Jobcenter oder Sozialamt.", [B["1-3"]], to_family="existenz", optional=["status"])
    route("asylblg", 30, "asylblg-land-reception", {"phase": "land_aufnahme"}, "Während der Pflicht, in einer Aufnahmeeinrichtung oder Unterkunft des Landes zu wohnen: Leistungsbehörde der Landesaufnahme nach Landesrecht.", [B["10a"]], to_kinds=["asylblg_aufnahme"])
    route("asylblg", 40, "asylblg-analog-36", {"months_of_stay": {"gte": 36}}, "Nach 36 Monaten Aufenthalt ohne wesentliche Unterbrechung: Analogleistungen entsprechend dem SGB XII (§ 2 AsylbLG); ob die weiteren Voraussetzungen vorliegen, ist eine Frage des Anspruchs, nicht der Zuständigkeit.", [B["2"]], to_kinds=["asylblg_analog"])
    route("asylblg", 50, "asylblg-grund", {}, "Grundleistungen nach § 3 AsylbLG bei der nach Landesrecht zuständigen Behörde des Verteilungs- bzw. Zuweisungsorts.", [B["10a"]], to_kinds=["asylblg_grund"])
    out["routes"] = R

    # ------------------------------------------------------------------ SGB II: BA register, typed gE/zkT
    ba_t = {x["traeger_nr"]: x for x in map(json.loads, open(f"{a.ba}/traeger.jsonl"))}
    ba_z = [json.loads(l) for l in open(f"{a.ba}/zuordnung.jsonl")]
    z1 = {(r["kreisschluessel"], r["jobcenter_traegernummer"]) for r in json.load(open(a.zkt1))}
    z2 = {(r["kreisschluessel"], r["ba_traegernummer"]) for r in json.load(open(a.zkt2))}
    zba = {(r["kreis_ags"], r["traeger_nr"]) for r in ba_z if ba_t[r["traeger_nr"]]["legal_form"] == "zkT"}
    if not (z1 == z2 == zba and len(zba) == 104):
        sys.exit(f"zkT lists disagree: run1 {len(z1)} run2 {len(z2)} BA {len(zba)}")
    sgb2_basis = [basis("§ 6 Abs. 1 SGB II", "sgb2-6"), basis("§ 6a SGB II", "sgb2-6a"), basis("§ 6d SGB II", "sgb2-6d"),
                  {"norm": "Anlage KomtrZV (104 zugelassene kommunale Träger)", "url": "https://www.gesetze-im-internet.de/komtrzv/anlage.html", "version": "zuletzt geändert durch V vom 29.05.2017 (BGBl. I S. 1349)", "read_on": READ_ON, "verified": False,
                   "note": "Not read for this build (not in the Kerf corpus); both research runs read it and their 104 Kreis/Trägernummer pairs equal the zkT rows of the BA register snapshot"}]
    out["derive"].append({"kind": "sgb2_traeger", "from_kind": "jobcenter", "levels": ["kreis"], "sources": ["ba"],
                          "derivation": "sgb2_traeger_from_ba_register", "lands": {c: sgb2_basis for c in LAND},
                          "fallbacks": [{"from_kind": "jobcenter", "level": "kreis", "derivation": "sgb2_traeger_from_register_office"},
                                        {"from_kind": "jobcenter", "level": "gemeinde", "derivation": "sgb2_traeger_from_register_office"}],
                          "exclude_names": ["%Schlichtungsstelle%"]})
    # Gemeinden that no register office covers: the BA register still names their Träger; list every
    # office that carries its Trägernummer (typed gE/zkT), so the answer names the Träger's offices
    by_kreis = defaultdict(set)
    for z in ba_z:
        by_kreis[z["kreis_ags"]].add(z["traeger_nr"])
    uncovered = [r["ags"] for r in db.execute("""SELECT g.ags FROM gemeinde g WHERE NOT EXISTS (SELECT 1 FROM competence c
                 JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL WHERE c.kind='jobcenter' AND c.rank=0
                 AND ((c.level='gemeinde' AND c.area=g.ags) OR (c.level='kreis' AND c.area=g.kreis_ags))) ORDER BY g.ags""")]
    gap_rows = 0
    for g in uncovered:
        nrs = by_kreis.get(g[:5], set())
        if len(nrs) != 1 or g == "06435014":
            continue
        (nr,) = nrs
        offices = db.execute("""SELECT a.id, a.name FROM authority_external_id e JOIN authority a ON a.id=e.authority_id
                     WHERE e.scheme='ba_traeger' AND e.value=? AND a.valid_to IS NULL ORDER BY a.id""", (nr,)).fetchall()
        for o in offices:
            key = f"ba-office-{o['id']}"
            out["authorities"][key] = {"match": {"id": o["id"], "name": o["name"]}}
            out["rows"].append({"rule": "sgb2-traeger-offices", "kind": "sgb2_traeger", "authority": key, "level": "gemeinde", "area": g, "rank": 0,
                                "legal_basis": sgb2_basis + [{"norm": f"BA-Gebietsstruktur der Grundsicherungsträger: Kreis {g[:5]} → Träger {nr} ({ba_t[nr]['legal_form']})", "url": "https://statistik.arbeitsagentur.de/", "version": "snapshot ba/2026-06-11", "read_on": READ_ON, "verified": True}],
                                "derivation": "sgb2_traeger_offices_of_ba_traeger", "review_due": REVIEW})
            gap_rows += 1
    print("uncovered Gemeinden", len(uncovered), "gap rows", gap_rows, file=sys.stderr)
    # offices of the register that answer for SGB II but carry no gE/zkT form: the BA register types
    # the Träger of their Kreis
    out["set_legal_form"] = [{"kreis": k, "legal_form": ba_t[next(iter(n))]["legal_form"]} for k, n in sorted(by_kreis.items()) if len(n) == 1]
    # Hanau: kreisfrei since 2026-01-01 (BA: Kreis 06415, gE 43106); the municipal register of this build still files it under 06435
    mkk = [r["ags"] for r in db.execute("SELECT ags FROM gemeinde WHERE kreis_ags='06435' ORDER BY ags")]
    if "06435014" in mkk:
        out["authorities"]["ba-43102"] = {"match": {"external_id": {"scheme": "ba_traeger", "value": "43102"}}}
        out["authorities"]["ba-43106"] = {"match": {"external_id": {"scheme": "ba_traeger", "value": "43106"}}}
        out["remove"].append({"kind": "sgb2_traeger", "level": "kreis", "area": "06435", "authority": "ba-43102"})
        lb = sgb2_basis[:3] + [{"norm": "BA-Gebietsstruktur der Grundsicherungsträger: Kreis 06415 → Träger 43106 (gE), Kreis 06435 → Träger 43102 (zkT)", "url": "https://statistik.arbeitsagentur.de/", "version": "snapshot ba/2026-06-11", "read_on": READ_ON, "verified": True}]
        for g in mkk:
            out["rows"].append({"rule": "hanau-kreisfrei", "kind": "sgb2_traeger", "authority": "ba-43106" if g == "06435014" else "ba-43102",
                                "level": "gemeinde", "area": g, "rank": 0, "legal_basis": lb, "review_due": REVIEW,
                                "source_url": "https://statistik.arbeitsagentur.de/ Gebietsstruktur Grundsicherungstraeger"})
        out["caveats"].append({"scope_level": "gemeinde", "scope_key": "06435014", "matter": "sgb2_traeger", "severity": "info", "source": "override:benefits:hanau-kreisfrei",
                               "text_de": "Hanau ist seit dem 1. Januar 2026 kreisfrei (Kreisschlüssel 06415) und hat ein eigenes Jobcenter (gemeinsame Einrichtung); das Gemeindeverzeichnis dieses Builds führt Hanau noch unter dem Main-Kinzig-Kreis."})

    # ------------------------------------------------------------------ SGB XII örtlicher Träger and AsylbLG local office
    def lb_land(code, items):
        return items
    # the register files überörtliche Träger and Land offices under 'sozialamt' too; they are never
    # the örtlicher Träger of the benefit kinds
    NOT_LOCAL = ["%Landschaftsverband%", "%Landeswohlfahrtsverband%", "%Kommunaler Sozialverband%", "%Kommunalverband für Jugend%",
                 "%Landesamt%", "%Ministerium%", "%Landesverwaltungsamt%", "%Senatsverwaltung%", "Bezirk %", "%Regierungspräsidium%"]
    ORTL = {  # Land -> verified Land provision naming the örtliche Träger (receipt id), else None
        "BW": ("§ 1 Abs. 1, § 2 AGSGB XII BW", "bw-agsgb12-1"), "BY": ("Art. 80 Abs. 1 AGSG", "by-agsg-80"),
        "BE": ("§ 2 Abs. 1 AG-SGB XII Berlin", "be-agsgb12-2"), "HE": ("§ 1 HAG/SGB XII", "he-hag-1"),
        "MV": ("§ 2 Abs. 2 Landesausführungsgesetz SGB XII M-V", "mv-sgb12-2"), "NW": ("§ 1 Abs. 1 AG-SGB XII NRW", "nw-sgb12-1"),
        "SL": ("§ 1 Abs. 2 AGSGB XII Saarland", "sl-sgb12-1"), "ST": ("§ 1 AG SGB XII Sachsen-Anhalt", "st-sgb12-1"),
        "SH": ("§ 1 Abs. 1 AG-SGB XII Schleswig-Holstein", "sh-sgb12-1"), "TH": ("§ 1 Abs. 1 ThürAGSGB XII", "th-sgb12-1"),
        "SN": ("§ 11 SächsAGSGB", "sn-sgb12-11"),
    }
    UNREAD_ORTL = {"NI": "Nds. AG SGB XII", "RP": "AGSGB XII Rheinland-Pfalz (Portal antwortete HTTP 500)", "BB": "AG-SGB XII Brandenburg (BRAVORS ohne zitierbare Gliederung)",
                   "HB": "BremAGSGB XII", "HH": "Anordnung über Zuständigkeiten nach dem SGB XII (Portal ohne zitierbare Gliederung)"}
    for kind in ("sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"):
        lands = {}
        for code, short in LAND.items():
            items = [basis("§ 3 Abs. 2 Satz 1 SGB XII", "sgb12-3")]
            if kind == "sgb12_kap4":
                items.append(basis("§ 46b Abs. 1 SGB XII", "sgb12-46b"))
            if short in ORTL and (ORTL[short][1] in receipts):
                items.append(basis(ORTL[short][0], ORTL[short][1]))
            elif short in ORTL or short in UNREAD_ORTL:
                items.append({"norm": UNREAD_ORTL.get(short, ORTL.get(short, ("",))[0]), "url": None, "version": None, "read_on": READ_ON, "verified": False,
                              "note": "Both research runs name Kreise/kreisfreie Städte (Stadtstaaten: Bezirke bzw. Stadtgemeinden); the Land provision could not be read for this build"})
            lands[code] = items
        out["derive"].append({"kind": kind, "from_kind": "sozialamt", "derivation": "benefit_kind_from_register_office", "lands": lands,
                              "exclude_names": NOT_LOCAL})
    ASY = {  # Land -> (norm, receipt) naming the AsylbLG authority after distribution
        "BW": ("§ 2 Abs. 2 Nr. 3, Abs. 4 FlüAG BW", "bw-flueag-2"), "BY": ("§ 12 Abs. 2 Nr. 2 DVAsyl", "by-dvasyl-12"),
        "BB": ("§ 3 Abs. 1 LAufnG Brandenburg", "bb-laufng-3"), "HE": ("§ 1 Satz 1 AsylbLG-DVO Hessen", "he-asyl-1"),
        "MV": ("§ 1 Satz 1 AG AsylbLG M-V", "mv-asyl-1"), "NW": ("§ 1 Abs. 1 Satz 1 AG AsylbLG NRW", "nw-asyl-1"),
        "RP": ("§ 2 Abs. 1 Nr. 2 Landesaufnahmegesetz RP", "rp-aufng-2"), "SL": ("§ 1 AGAsylbLG Saarland", "sl-asyl-1"),
        "SN": ("§ 2 Abs. 1 Nr. 3, Abs. 2 SächsFlüAG", "sn-flueag-2"), "SH": ("§ 7 Abs. 1 Landesaufnahmegesetz SH", "sh-asyl-7"),
        "TH": ("§ 1 Abs. 1 ThürDVOAsylbLG", "th-asyl-1"),
    }
    UNREAD_ASY = {"NI": "Nds. Aufnahmegesetz", "ST": "AsylbLG-Zuständigkeitsrecht Sachsen-Anhalt", "HB": "Verordnung über die für die Durchführung des AsylbLG zuständigen Behörden (Bremen)", "HH": "Anordnung über Zuständigkeiten nach dem AsylbLG (Hamburg)"}
    for kind in ("asylblg_grund", "asylblg_analog"):
        lands = {}
        for code, short in LAND.items():
            if short == "BE":
                continue  # LAF, explicit rows below
            items = [basis("§ 10 AsylbLG", "asylblg-10")]
            if kind == "asylblg_analog":
                items.append(basis("§ 2 Abs. 1 AsylbLG", "asylblg-2-1"))
            if short in ASY:
                items.append(basis(ASY[short][0], ASY[short][1]))
            else:
                items.append({"norm": UNREAD_ASY[short], "url": None, "version": None, "read_on": READ_ON, "verified": False,
                              "note": "Both research runs name the same local authority; the Land provision could not be read for this build"})
            lands[code] = items
        out["derive"].append({"kind": kind, "from_kind": "asylblg_behoerde", "derivation": "benefit_kind_from_register_office", "lands": lands,
                              "exclude_names": NOT_LOCAL + ["%Elterngeld%", "%Ausbildungsförderung%", "%Arbeitsmigration%", "%Fachkräfte%", "%Einbürgerung%", "%Staatsangehörigkeit%"]})

    # ------------------------------------------------------------------ Land reception (asylblg_aufnahme) and Berlin/Hamburg
    def rb_kreise(prefix):
        return sorted(k for k in kreise if k.startswith(prefix))
    def add_rows(key, kind, areas, level, lb, rule, rank=0, cond=None, stype=None):
        for ar in areas:
            out["rows"].append({"rule": rule, "kind": kind, "authority": key, "level": level, "area": ar, "rank": rank,
                                "conditions": cond, "supervision_type": stype, "legal_basis": lb, "review_due": REVIEW})
    def existing(key, name, kind=None):
        if card_id(name, kind) is None:
            sys.exit(f"expected card missing: {name}")
        out["authorities"][key] = {"match": {"name": name, "kind": kind or ""}}
    # BY: Regierung of the Regierungsbezirk (Sachleistungen), § 12 Abs. 2 Nr. 1, § 14 Abs. 1 DVAsyl
    BYR = {"091": "Regierung von Oberbayern", "092": "Regierung von Niederbayern", "093": "Regierung der Oberpfalz", "094": "Regierung von Oberfranken",
           "095": "Regierung von Mittelfranken", "096": "Regierung von Unterfranken", "097": "Regierung von Schwaben"}
    for p, n in BYR.items():
        existing("by-" + p, n, "aufsichtsbehoerde")
        add_rows("by-" + p, "asylblg_aufnahme", rb_kreise(p), "kreis", [basis("§ 12 Abs. 2 Nr. 1, § 14 Abs. 1 DVAsyl", "by-dvasyl-14")], "by-aufnahme")
    out["caveats"].append({"scope_level": "land", "scope_key": "09", "matter": "asylblg_aufnahme", "severity": "warn", "source": "override:benefits:by-aufnahme",
                           "text_de": "Bayern: Während der Wohnpflicht in Aufnahmeeinrichtung, Regierungsaufnahmestelle oder Gemeinschaftsunterkunft gewährt die Regierung die Sachleistungen; die Geldleistungen gewährt der Landkreis bzw. die kreisfreie Gemeinde (§ 14 Abs. 1 und 2 DVAsyl). Für die Transitunterkunft am Flughafen München ist das Landesamt für Asyl und Rückführungen zuständig."})
    out["caveats"].append({"scope_level": "land", "scope_key": "09", "matter": "asylblg_grund", "severity": "info", "source": "override:benefits:by-aufnahme",
                           "text_de": "Bayern: Wer in einer Gemeinschaftsunterkunft wohnt, erhält die Sachleistungen von der Regierung, die Geldleistungen vom Landkreis bzw. der kreisfreien Gemeinde (§ 14 Abs. 1 und 2 DVAsyl)."})
    # BW: Regierungspräsidium (höhere Aufnahmebehörde) of the facility's Regierungsbezirk
    BWR = {"081": "Regierungspräsidium Stuttgart", "082": "Regierungspräsidium Karlsruhe", "083": "Regierungspräsidium Freiburg", "084": "Regierungspräsidium Tübingen"}
    bw_lb = [basis("§ 2 Abs. 2 Nr. 2, Abs. 3 FlüAG BW", "bw-flueag-2"), basis("§ 12 AAZuVO", "bw-aazuvo-12")]
    for p, n in BWR.items():
        existing("bw-" + p, n, "aufsichtsbehoerde")
        add_rows("bw-" + p, "asylblg_aufnahme", rb_kreise(p), "kreis", bw_lb, "bw-aufnahme")
    # NW: Bezirksregierung in whose district the facility lies (§ 1 Abs. 1 Satz 2 AG AsylbLG NRW)
    NWR = {"051": "Bezirksregierung Düsseldorf", "053": "Bezirksregierung Köln", "055": "Bezirksregierung Münster", "057": "Bezirksregierung Detmold", "059": "Bezirksregierung Arnsberg"}
    for p, n in NWR.items():
        existing("nw-" + p, n, "aufsichtsbehoerde")
        add_rows("nw-" + p, "asylblg_aufnahme", rb_kreise(p), "kreis", [basis("§ 1 Abs. 1 Satz 2 AG AsylbLG NRW", "nw-asyl-1")], "nw-aufnahme")
    # single Land bodies with existing cards
    for key, name, kind, code, lb in [
        ("he-giessen", "Regierungspräsidium Gießen", "aufsichtsbehoerde", "06", [basis("§ 1 Satz 2 AsylbLG-DVO Hessen (jeweilige Landeseinrichtung)", "he-asyl-1")]),
        ("th-lvwa", "Thüringer Landesverwaltungsamt", "aufsichtsbehoerde", "16", [basis("§ 1 Abs. 2 ThürDVOAsylbLG", "th-asyl-1")]),
        ("rp-add", "Aufsichts- und Dienstleistungsdirektion (ADD)", "aufsichtsbehoerde", "07", [basis("§ 2 Abs. 1 Nr. 1 Landesaufnahmegesetz RP (Aufnahmeeinrichtungen)", "rp-aufng-2")]),
        ("sn-lds", "Landesdirektion Sachsen", "aufsichtsbehoerde", "14", [basis("§ 2 Abs. 1 Nr. 2 SächsFlüAG (höhere Unterbringungsbehörde)", "sn-flueag-2", verified=False)]),
        ("be-laf", "Landesamt für Flüchtlingsangelegenheiten (LAF) Berlin", "asylblg_behoerde", "11", [{"norm": "Nr. 2 VV ZustAsylbLG Berlin", "url": "https://sozialrecht.berlin.de/kategorie/ausfuehrungsvorschriften/vv-zustasylblg-1615057.html", "version": None, "read_on": READ_ON, "verified": False, "note": "Administrative regulation cited by both research runs; not read for this build"}]),
        ("hh-m43", "Amt für Migration - Leistungen für Asylbewerber Referat M43", "asylblg_behoerde", "02", [{"norm": "Anordnung über Zuständigkeiten nach dem AsylbLG (Hamburg)", "url": "https://www.landesrecht-hamburg.de/bsha/document/jlr-NNLHH00006452", "version": None, "read_on": READ_ON, "verified": False, "note": "Both research runs: Amt für Migration (BIS) für Asylbewerberleistungen, auch nach Verteilung; portal served no citable provisions"}]),
    ]:
        existing(key, name, kind)
        add_rows(key, "asylblg_aufnahme", [code], "land", lb, key + "-aufnahme")
    # Berlin: LAF also after distribution (both runs); Bezirksämter in the cases of Nr. 3–5 VV ZustAsylbLG
    for kind in ("asylblg_grund", "asylblg_analog"):
        add_rows("be-laf", kind, ["11"], "land", out["rows"][-1]["legal_basis"], "be-laf")
    for kind in ("asylblg_grund", "asylblg_analog", "asylblg_aufnahme"):
        out["caveats"].append({"scope_level": "land", "scope_key": "11", "matter": kind, "severity": "warn", "source": "override:benefits:be-laf",
                           "text_de": "Berlin: Das Landesamt für Flüchtlingsangelegenheiten bleibt für zugewiesene Asylsuchende auch außerhalb der Erstaufnahme zuständig; nach Nr. 3–5 VV ZustAsylbLG können nach Ablehnung bestimmte Fälle an das Bezirksamt übergehen. Rechtsgrundlage (Verwaltungsvorschrift) für diesen Build nicht gelesen — vor dem Versand prüfen."})

    # Land reception bodies named by law or by both runs whose postal card is not in the register:
    # the answer stays not_found, the caveat names the body
    NOCARD = {
        "01": ("das Landesamt für Zuwanderung und Flüchtlinge Schleswig-Holstein", "§ 7 Abs. 3 Landesaufnahmegesetz SH, gelesen"),
        "10": ("das Landesverwaltungsamt (Saarland)", "§ 2 AGAsylbLG Saarland, gelesen"),
        "13": ("das Land (Landesamt für innere Verwaltung, Amt für Migration und Flüchtlingsangelegenheiten)", "§ 1 Satz 2 AG AsylbLG M-V, gelesen; Behörde nach beiden Recherchen"),
        "12": ("die Zentrale Ausländerbehörde des Landes Brandenburg", "§ 3 Abs. 2 LAufnG Brandenburg, gelesen"),
        "03": ("die Landesaufnahmebehörde Niedersachsen", "nach beiden Recherchen; Landesrecht für diesen Build nicht gelesen"),
        "04": ("die Senatorin für Arbeit, Soziales, Jugend und Integration (Durchführung: Amt für Soziale Dienste)", "nach beiden Recherchen; Landesrecht für diesen Build nicht gelesen"),
        "15": ("die nach Landesrecht zuständige Landesstelle bzw. der Landkreis am Standort der Landesaufnahmeeinrichtung", "die beiden Recherchen unterscheiden sich; nicht geprüft"),
    }
    for code, (body, why) in NOCARD.items():
        out["caveats"].append({"scope_level": "land", "scope_key": code, "matter": "asylblg_aufnahme", "severity": "warn", "source": "override:benefits:reception-no-card",
                               "text_de": f"Während der Landesaufnahme ist {body} zuständig ({why}). Die Anschrift ist im Register dieses Builds nicht erfasst — vor dem Versand ermitteln."})
    # ------------------------------------------------------------------ Land caveats for what is not modelled
    UEB = {
        "09": "Bayern: Der Bezirk ist zuständig für alle Leistungen der Hilfe zur Pflege (7. Kapitel), die Blindenhilfe (§ 72 SGB XII) sowie Leistungen des 5., 8. und 9. Kapitels in (teil)stationären Einrichtungen oder neben laufender Hilfe zur Pflege bzw. Eingliederungshilfe (Art. 82 AGSG). Dann nicht das örtliche Sozialamt anschreiben.",
        "05": "Nordrhein-Westfalen: Der Landschaftsverband (LVR bzw. LWL) ist als überörtlicher Träger für die in § 2a AG-SGB XII NRW genannten Leistungen zuständig (u. a. Blindenhilfe, bestimmte Leistungen in Einrichtungen); er hat Aufgaben teils auf Kreise und kreisfreie Städte übertragen.",
        "06": "Hessen: Der Landeswohlfahrtsverband Hessen ist als überörtlicher Träger u. a. für Hilfe zur Pflege in Einrichtungen bei erstmaligem Bezug vor der Regelaltersgrenze und für weitere in § 2 HAG/SGB XII genannte Hilfen zuständig.",
        "14": "Sachsen: Der Kommunale Sozialverband Sachsen ist für (teil)stationäre Leistungen an Personen ab 18 zuständig, mit Ausnahmen (§ 13 SächsAGSGB).",
        "15": "Sachsen-Anhalt: Das Land (Landesamt) ist überörtlicher Träger u. a. für Hilfe zur Pflege, (teil)stationäre Hilfen nach §§ 67–69 und Blindenhilfe (§§ 2–4 AG SGB XII).",
        "10": "Saarland: Das Landesamt für Soziales nimmt die überörtlichen Aufgaben wahr, u. a. Blindenhilfe und (teil)stationäre Pflege bis zum 65. Lebensjahr (§ 2 AGSGB XII).",
        "11": "Berlin: Für bestimmte Fälle (u. a. stationäre Pflege außerhalb Berlins, parallele Eingliederungshilfe nach § 2a AG-SGB XII) sind das Landesamt für Gesundheit und Soziales bzw. besondere Stellen zuständig.",
        "07": "Rheinland-Pfalz: Das Landesamt für Soziales, Jugend und Versorgung ist überörtlicher Träger für die in § 2 Abs. 2 AGSGB XII genannten Leistungen (u. a. Blindenhilfe, §-67-Einrichtungen).",
        "03": "Niedersachsen: Das Land ist überörtlicher Träger; die örtlichen Träger sind zur Durchführung herangezogen. Prüfen, ob für die Leistung (insbesondere bei Personen unter 18 Jahren) eine besondere Landeszuständigkeit besteht.",
        "01": "Schleswig-Holstein: Nach beiden Recherchen ist das Land (Sozialministerium) für erforderliche (teil)stationäre Hilfen nach dem 8. Kapitel und damit zusammenhängende Leistungen zuständig (§ 2 AG-SGB XII).",
    }
    for code, text in UEB.items():
        for kind in ("sgb12_kap5_9_ortlich",):
            out["caveats"].append({"scope_level": "land", "scope_key": code, "matter": kind, "severity": "warn", "source": "override:benefits:ueberoertlich-not-modelled",
                                   "text_de": text + " Diese überörtliche Zuständigkeit ist in diesem Build nicht als eigene Zuordnung erfasst — vor dem Versand prüfen."})
    for code in ("02", "11"):
        for kind in ("sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"):
            out["caveats"].append({"scope_level": "land", "scope_key": code, "matter": kind, "severity": "warn", "source": "override:benefits:district-office",
                                   "text_de": "Zuständig ist das Sozialamt des Bezirksamts des Wohnbezirks. Das Register dieses Builds nennt für die ganze Stadt nur eine Stelle; die Bezirkszuordnung ist nicht erfasst — Bezirk vor dem Versand bestimmen."})
    for short, why in list(UNREAD_ORTL.items()):
        for kind in ("sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"):
            out["caveats"].append({"scope_level": "land", "scope_key": CODE[short], "matter": kind, "severity": "info", "source": "override:benefits:land-text-not-read",
                                   "text_de": f"Die landesrechtliche Bestimmung ({why}) wurde für diesen Build nicht am Normtext geprüft; beide Recherchen nennen übereinstimmend die Kreise bzw. kreisfreien Städte als örtliche Träger (§ 3 Abs. 2 SGB XII)."})
    for short, why in UNREAD_ASY.items():
        for kind in ("asylblg_grund", "asylblg_analog"):
            out["caveats"].append({"scope_level": "land", "scope_key": CODE[short], "matter": kind, "severity": "info", "source": "override:benefits:land-text-not-read",
                                   "text_de": f"Die landesrechtliche Bestimmung ({why}) wurde für diesen Build nicht am Normtext geprüft; beide Recherchen nennen übereinstimmend die örtliche Leistungsbehörde."})
    out["caveats"].append({"scope_level": "land", "scope_key": "09", "matter": "sgb12_kap4", "severity": "warn", "source": "override:benefits:ueberoertlich-not-modelled",
                           "text_de": "Bayern: Leistungen nach dem 3. und 4. Kapitel, die zugleich mit laufenden oder stationären Leistungen der Hilfe zur Pflege oder Eingliederungshilfe bezogen werden, bewilligt der Bezirk (Art. 82 Nr. 4 AGSG) — dann nicht das örtliche Sozialamt anschreiben."})

    # ------------------------------------------------------------------ supervision: the 59 agreed records
    rec = json.load(open(a.agreed))
    sup_used, sup_skipped = 0, []
    def sup_key(r):
        return "sup-" + r["land"].lower() + "-" + "".join(ch for ch in r["supervisor"]["name"].lower() if ch.isalnum())[:40]
    def sup_card(r):
        key = sup_key(r)
        if key in out["authorities"]:
            return key
        s = r["supervisor"]
        cid = card_id(s["name"])
        if cid is not None:
            out["authorities"][key] = {"match": {"name": s["name"], "kind": ""}}
        else:
            kind = "ministerium" if any(w in s["name"] for w in ("Ministerium", "Senatsverwaltung", "Senatorin", "Staatsministerium")) else "aufsichtsbehoerde"
            card = {"kind": kind, "name": s["name"], "street": s.get("street"), "plz": s.get("postcode"), "city": s.get("city"),
                    "phone": s.get("phone"), "email": s.get("email"), "web": (r.get("cards_run1") or [{}])[0].get("url")}
            out["authorities"][key] = {"card": card, "source": (r.get("cards_run1") or [{}])[0].get("url"), "date": READ_ON}
        return key
    def areas_for(r):
        code = CODE[r["land"]]
        txt = (r["supervised_run1"] + " " + r["supervised_run2"])
        name = r["supervisor"]["name"]
        for p, n in {**BWR, **NWR, "064": "Regierungspräsidium Darmstadt", "065": "Regierungspräsidium Gießen", "066": "Regierungspräsidium Kassel"}.items():
            if name == n:
                ks = rb_kreise(p)
                if r["land"] == "NW" and r["subject"] == "asylblg":
                    # only the kreisfreie Städte (and the Stadt Aachen by its special status)
                    gem = [("gemeinde", "05334002")] if p == "053" else []
                    return [("kreis", k) for k in ks if "Kreisfreie Stadt" in (kreise[k]["kind"] or "")] + gem
                if name == "Regierungspräsidium Darmstadt" and r["subject"] == "asylblg":
                    return [("kreis", k) for k in ks if k not in ("06412", "06414")]
                return [("kreis", k) for k in ks]
        if r["land"] == "HE" and r["subject"] == "asylblg" and "Wiesbaden" in txt:
            return [("kreis", "06412"), ("kreis", "06414")]
        if name == "Kreis Mettmann":
            return [("kreis", "05158")]
        return [("land", code)]
    KINDS = {
        ("sozialamt_sgb12", "Rechtsaufsicht"): ["sgb12_kap3_ortlich", "sgb12_kap5_9_ortlich"],
        ("sozialamt_sgb12", "Fachaufsicht"): ["sgb12_kap4"],
        ("sozialamt_sgb12", "Rechts- und Fachaufsicht"): ["sgb12_kap4"],
        ("sozialamt_sgb12", "Bezirksaufsicht"): ["sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"],
        ("asylblg", "Fachaufsicht"): ["asylblg_grund", "asylblg_analog"],
        ("asylblg", "Rechtsaufsicht"): ["asylblg_grund", "asylblg_analog"],
        ("asylblg", "Sonderaufsicht"): ["asylblg_grund", "asylblg_analog"],
    }
    seen_area = defaultdict(set)
    for r in rec:
        typ = r["kind_of_supervision"]
        txt = r["supervised_run1"] + " " + r["supervised_run2"]
        kinds = KINDS.get((r["subject"], typ))
        if r["land"] == "NW" and r["supervisor"]["name"] == "Kreis Mettmann":
            kinds = ["sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"]
        if r["subject"] == "asylblg" and "Erstaufnahme" in r["supervised_run1"] and "Erstaufnahme" in r["supervised_run2"]:
            kinds = ["asylblg_aufnahme"]  # both runs: the Land reception bodies are the supervised ones
        if r["land"] == "BE" and r["subject"] == "asylblg":
            if r["supervised_run1"].startswith("Landesamt"):
                kinds = ["asylblg_grund", "asylblg_analog", "asylblg_aufnahme"]
            else:
                sup_skipped.append((r["land"], r["supervisor"]["name"], typ, "Bezirksämter as AsylbLG offices are not modelled (LAF answers in Berlin)"))
                continue
        if not kinds:
            sup_skipped.append((r["land"], r["supervisor"]["name"], typ, "no kind mapping")); continue
        key = sup_card(r)
        lb = []
        for b in r["basis_run1"]:
            lb.append({"norm": b["norm"], "url": b["url"], "version": b.get("version"), "read_on": b.get("read_on"), "verified": False, "note": "cited by both research runs (run 1 wording)"})
        # norms read for this build that state this supervision
        own = {("BW", "sozialamt_sgb12"): ("§ 1 Abs. 4 und 5 AGSGB XII BW", "bw-agsgb12-1"), ("HE", "sozialamt_sgb12"): ("§ 9 HAG/SGB XII", "he-hag-9"),
               ("TH", "sozialamt_sgb12"): ("§ 1a ThürAGSGB XII", "th-sgb12-1a"), ("SN", "asylblg"): ("§ 2 Abs. 4 SächsFlüAG", "sn-flueag-2"),
               ("BY", "asylblg"): ("§ 13 DVAsyl", "by-dvasyl-13")}.get((r["land"], r["subject"]))
        if own and own[1] in receipts:
            lb.insert(0, basis(own[0], own[1]))
        for kind in kinds:
            for level, area in areas_for(r):
                if (kind, area, key) in seen_area[kind]:
                    continue
                seen_area[kind].add((kind, area, key))
                out["rows"].append({"rule": "supervision-" + key, "kind": kind, "authority": key, "level": level, "area": area, "rank": 1,
                                    "supervision_type": typ, "legal_basis": lb, "review_due": REVIEW})
        sup_used += 1
    # Bavaria (round 1, verified Art. 80 Abs. 1 Satz 3 AGSG and § 13 DVAsyl): Regierung
    for p, n in BYR.items():
        add_rows("by-" + p, "sgb12_kap3_ortlich", rb_kreise(p), "kreis", [basis("Art. 80 Abs. 1 Satz 3 AGSG", "by-agsg-80")], "by-rechtsaufsicht", rank=1, stype="Rechtsaufsicht")
        add_rows("by-" + p, "sgb12_kap5_9_ortlich", rb_kreise(p), "kreis", [basis("Art. 80 Abs. 1 Satz 3 AGSG", "by-agsg-80")], "by-rechtsaufsicht", rank=1, stype="Rechtsaufsicht")
        add_rows("by-" + p, "asylblg_grund", rb_kreise(p), "kreis", [basis("§ 13 DVAsyl", "by-dvasyl-13")], "by-fachaufsicht", rank=1, stype="Fachaufsicht")
        add_rows("by-" + p, "asylblg_analog", rb_kreise(p), "kreis", [basis("§ 13 DVAsyl", "by-dvasyl-13")], "by-fachaufsicht", rank=1, stype="Fachaufsicht")
    # BW/HE Ministry rows of the agreed set duplicate per Kreis? keep: Land-level oberste Aufsicht next to the RP
    # ------------------------------------------------------------------ supervision types of earlier reviewed rows
    TYPES = {"bb-masgz": "Aufsicht", "be-seninnsport": "Aufsicht", "hb-senatorin-inneres": "Fachaufsicht", "hh-bis": "Rechts- und Fachaufsicht",
             "nw-arnsberg": "Aufsicht", "nw-detmold": "Aufsicht", "nw-duesseldorf": "Aufsicht", "nw-koeln": "Aufsicht", "nw-muenster": "Aufsicht"}
    import pathlib
    ov = json.load(open(pathlib.Path(__file__).resolve().parent.parent / "src/ingest/overrides.json"))
    for name, e in ov:
        if not name.startswith("2026-12-02-") or "aufsicht" not in name:
            continue
        slug = name.split("aufsicht-", 1)[1].removesuffix(".yaml")
        for kind in sorted({c["kind"] for c in e.get("competences", []) if c.get("rank", 0) > 0}):
            t = TYPES.get(slug, "Rechtsaufsicht" if kind == "sozialamt" else "Fachaufsicht")
            out["supervision_types"].append({"override": name, "kind": kind, "supervision_type": t,
                                             "legal_basis": [{"norm": e["reason"].split(":")[0][:160], "url": e["source"], "read_on": e["date"], "verified": True, "note": "reviewed override entry; see its reason"}]})
    round1 = sorted(out["authorities"])  # the loader used key order in round 1: keep those ids
    if a.round_b:
        sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
        import gen_round_b
        print("round b:", json.dumps(gen_round_b.apply(out, db, kreise, receipts, basis), ensure_ascii=False), file=sys.stderr)
    out["authority_order"] = [k for k in round1 if k in out["authorities"]] + sorted(k for k in out["authorities"] if k not in round1)
    json.dump(dashless(out), open(a.out, "w"), ensure_ascii=False, indent=1, sort_keys=True)
    print(json.dumps({"routes": len(R), "derive": len(out["derive"]), "rows": len(out["rows"]), "authorities": len(out["authorities"]),
                      "new_cards": sum(1 for v in out["authorities"].values() if "card" in v), "caveats": len(out["caveats"]),
                      "supervision_records_used": sup_used, "skipped": sup_skipped, "supervision_types": len(out["supervision_types"]),
                      "receipts": len(receipts)}, ensure_ascii=False, indent=1))

if __name__ == "__main__":
    main()
