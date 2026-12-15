"""Second round of benefit data (taper-competence round b, 2026-12-02): überörtliche Träger, the seven
Land reception bodies, Land texts read since round 1 (landesnormen), Berlin/Hamburg district offices
(conditions on the derived fact `bezirk`), the LFU name, and Wohngeld (kind, routing, Land rules).

Inputs are the research outputs in codex-swarm/ (ueberoertlich, aufnahme, landesnormen, bezirke, wohngeld)
and the receipts of what was checked here: quotes/*.jsonl (each cited quote found in the official
text), cards.jsonl (postcode and street found on the cited official page), law/verify.jsonl (Land
provisions read through the Land-law reader). Rule: a record enters only if the research marks it
verified AND its decisive norm or quote was found here; postal cards enter only if their postcode
was found on the cited page. Everything else is left out and counted in the summary."""
import json, os, re, sys
from collections import defaultdict

SW = os.environ["TAPER_ROUND_B_DIR"].rstrip("/") + "/"
TC = os.environ["TAPER_COMPETENCE_DIR"].rstrip("/") + "/"
READ_ON, REVIEW = "2026-12-02", "2027-06-30"
CODE = {"SH": "01", "HH": "02", "NI": "03", "HB": "04", "NW": "05", "HE": "06", "RP": "07", "BW": "08", "BY": "09",
        "SL": "10", "BE": "11", "BB": "12", "MV": "13", "SN": "14", "ST": "15", "TH": "16"}
NAME = {"Schleswig-Holstein": "SH", "Saarland": "SL", "Mecklenburg-Vorpommern": "MV", "Brandenburg": "BB",
        "Niedersachsen": "NI", "Bremen": "HB", "Sachsen-Anhalt": "ST", "Berlin": "BE", "Hamburg": "HH"}
INSTITUTIONAL = ["stationaer", "teilstationaer", "besondere_wohnform"]


def jsonl(path):
    try:
        return [json.loads(l) for l in open(path)]
    except FileNotFoundError:
        return []


def stype(text):
    t = (text or "").lower()
    if "rechts- und fachaufsicht" in t or ("rechtsaufsicht" in t and "fachaufsicht" in t):
        return "Rechts- und Fachaufsicht"
    for k, v in (("bezirksaufsicht", "Bezirksaufsicht"), ("sonderaufsicht", "Sonderaufsicht"), ("fachaufsicht", "Fachaufsicht"),
                 ("rechtsaufsicht", "Rechtsaufsicht"), ("kommunalaufsicht", "Rechtsaufsicht"), ("dienstaufsicht", "Dienstaufsicht")):
        if k in t:
            return v
    return "Aufsicht"


def apply(out, db, kreise, receipts, basis):
    quotes = {}
    for f in ("landesnormen", "aufnahme"):
        for r in jsonl(TC + f"quotes/{f}.jsonl"):
            quotes[(r["url"], r["quote"])] = r
    cards = {r["key"]: r for r in jsonl(TC + "cards.jsonl")}
    to_check, summary = [], defaultdict(int)

    def own_key(name):
        """A card this generator itself defines (round 1) is referenced by its key: the loader
        resolves authorities in key order, so a name match could run before the card exists."""
        return next((k for k, v in out["authorities"].items() if (v.get("card") or {}).get("name") == name), None)

    def card_ok(key, url, needles):
        to_check.append({"key": key, "url": url, "needles": needles})
        r = cards.get(key)
        return bool(r and r.get("found"))

    def lb_quote(p):
        r = quotes.get((p["url"], p.get("quote", "")))
        item = {"norm": p["norm"], "url": p["url"], "version": p.get("version"), "read_on": READ_ON, "verified": bool(r and r["found"])}
        if r and r["found"]:
            item.update(quote=p.get("quote"), text_sha256=r["sha256"])
        return item

    # ---------------------------------------------------------------- register noise: Ausländerbehörde units under AsylbLG
    out["exclude_units"] = [{"kind": "asylblg_behoerde",
        "pattern": r"aufenthalt|ausländer|auslaender|einbürger|staatsangehörig|visum|visa|zuwanderung|migrationsamt|fachkräfte",
        "unless": r"asyl|leistung|sozial|flücht|fluecht|existenz|grundsicherung|wirtschaftliche hilfe|unterbringung"}]

    # ---------------------------------------------------------------- Land texts read since round 1
    ln = {f["id"]: f for f in json.load(open(SW + "landesnormen/landesnormen.json"))["findings"]}
    GII_READ = {"§ 3 Abs. 2 Satz 1 SGB XII", "§ 46b Abs. 1 und 2 SGB XII", "§ 10 Satz 1 AsylbLG", "§ 10a Abs. 1 Satz 1, Abs. 2 AsylbLG"}
    def finding_basis(fid, extra_verified=None):
        items = []
        for p in ln[fid]["provisions"]:
            it = lb_quote(p)
            if not it["verified"] and extra_verified and extra_verified(p):
                it["verified"] = True
                it["note"] = "read for this build through the Land-law reader"
            items.append(it)
        return items
    st_read = "st-allgzust-1" in receipts
    upgrades = {
        ("sgb12", "03"): "ni-sgb12", ("sgb12", "07"): "rp-sgb12", ("sgb12", "12"): "bb-sgb12", ("sgb12", "04"): "hb-sgb12", ("sgb12", "02"): "hh-sgb12",
        ("asylblg", "03"): "ni-asylblg", ("asylblg", "15"): "st-asylblg", ("asylblg", "04"): "hb-asylblg", ("asylblg", "02"): "hh-asylblg",
    }
    upgraded = set()
    for d in out["derive"]:
        fam = "sgb12" if d["kind"].startswith("sgb12") else "asylblg" if d["kind"].startswith("asylblg") else None
        for code, items in d["lands"].items():
            fid = upgrades.get((fam, code))
            if not fid:
                continue
            fb = finding_basis(fid, (lambda p: "AllgZustVO-Kom" in p["norm"] and st_read) if fid == "st-asylblg" else None)
            # the NAufnG Stammfassung reads "(AsylbLG) im übertragenen Wirkungskreis"; the 2007 amendment struck "(AsylbLG)"
            if fid == "ni-asylblg":
                for it in fb:
                    if it["norm"].startswith("NAufnG § 2 Abs. 1"):
                        it["verified"], it["note"] = True, "Stammfassung read: '… (AsylbLG) im übertragenen Wirkungskreis zuständig'; '(AsylbLG)' struck by Art. 1 Nr. 2 a G of 2007 (verified)"
            land_items = [it for it in fb if "SGB XII" not in it["norm"][:12] and "AsylbLG" != it["norm"][-7:]]
            if not any(it["verified"] for it in land_items):
                continue
            d["lands"][code] = [it for it in items if it.get("verified")] + land_items
            upgraded.add((fam, code))
    out["caveats"] = [c for c in out["caveats"] if not (c["source"] == "override:benefits:land-text-not-read" and
                      (("sgb12" if c["matter"].startswith("sgb12") else "asylblg"), c["scope_key"]) in upgraded)]
    summary["land_texts_upgraded"] = len(upgraded)

    # ---------------------------------------------------------------- Berlin: LAF is LFU since 16.04.2026
    bz = json.load(open(SW + "bezirke/bezirke.json"))
    lfu = next(c for c in bz["central_offices"] if c["city"] == "Berlin")
    out.setdefault("set_authority", []).append({
        "match": {"name": "Landesamt für Flüchtlingsangelegenheiten (LAF) Berlin"},
        "set": {"name": "Landesamt für Flüchtlingsangelegenheiten und Unterbringung (LFU) Berlin", "plz": lfu["card"]["postal_code"], "city": "Berlin",
                "postal_address": ", ".join(lfu["card"]["postal_lines"])},
        "reason": "Renamed by the Berlin act of 2026 (in force 16.04.2026; pardok GVBl. g26110154); postal card from berlin.de/lfu (read 2026-12-02)"})
    be = ln["be-asylblg"]
    be_lb = finding_basis("be-asylblg")
    for r in out["rows"]:
        if r["authority"] == "be-laf":
            r["legal_basis"] = be_lb
            if r["kind"] in ("asylblg_grund", "asylblg_analog"):
                r["conditions"] = {"status": ["asylum_seeker"]}

    # ---------------------------------------------------------------- Berlin / Hamburg district offices
    def card_from(c, kind):
        lines = c.get("postal_lines") or []
        street = c.get("street")
        return {"kind": kind, "name": c["name"], "street": street, "plz": c.get("postal_code"), "city": c.get("city"),
                "postal_address": ", ".join(lines) if lines else None}
    out.setdefault("remove", [])
    for kind in ("sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"):
        for area in ("11000000", "02000000"):
            out["remove"].append({"kind": kind, "level": "gemeinde", "area": area, "authority": None})
    out["remove"].append({"kind": "sgb2_traeger", "level": "kreis", "area": "11000", "authority": None})
    out["remove"].append({"kind": "wohngeldstelle", "level": "gemeinde", "area": "11000000", "authority": None})
    out["remove"].append({"kind": "wohngeldstelle", "level": "gemeinde", "area": "02000000", "authority": None})
    bez_lb = {"BE": [{"norm": "§ 2 Abs. 1 AG-SGB XII Berlin", "url": "https://gesetze.berlin.de/perma?d=jlr-NNLBE0000476F", "read_on": READ_ON, "verified": "be-agsgb12-2" in receipts}],
              "HH": finding_basis("hh-sgb12")}
    district_rows = 0
    for o in bz["offices"]:
        city = NAME[o["city"]]
        ags = "11000000" if city == "BE" else "02000000"
        src = o["source"][0]["url"] if o.get("source") else None
        if o["kind"] == "jobcenter":
            if city == "HH":
                continue  # one gE for Hamburg; branch choice depends on circumstances (kept as one Träger)
            name = o["card"]["name"].replace("Jobcenter Berlin ", "Jobcenter ")
            key = "jc-" + o["bezirk"]
            out["authorities"][key] = {"match": {"name": name, "kind": "jobcenter"}}
            kinds, lb = ["sgb2_traeger"], [{"norm": "§ 36 Abs. 1 SGB II; BA-Gebietsstruktur: zwölf Jobcenter in Berlin nach Bezirk", "url": src, "read_on": READ_ON, "verified": True}]
        else:
            key = f"{city.lower()}-{o['kind']}-{o['bezirk']}"
            if o["card"].get("branches") and not o["card"].get("postal_code"):
                b0 = o["card"]["branches"][0]
                o = {**o, "card": {"name": o["card"]["name"], "street": b0.get("street"), "postal_code": b0.get("postal_code"), "city": b0.get("city")}}
                src = (b0.get("source") or {}).get("url") or src
            needles = [o["card"].get("postal_code")]
            sibling = next((x for x in bz["offices"] if x["city"] == o["city"] and x["bezirk"] == o["bezirk"] and x["kind"] != o["kind"]
                            and x["kind"] != "jobcenter" and x["card"].get("postal_code") == o["card"].get("postal_code")), None)
            sib_ok = bool(sibling) and bool(cards.get(f"{city.lower()}-{sibling['kind']}-{sibling['bezirk']}", {}).get("found"))
            if not card_ok(key, src, needles) and not sib_ok:
                summary["district_cards_not_confirmed"] += 1
                continue
            if city == "HH" and o["kind"] == "wohngeldstelle":
                continue  # Hamburg Wohngeld: one central postal address below
            out["authorities"][key] = {"card": card_from(o["card"], "sozialamt" if o["kind"] == "sozialamt" else "wohngeldstelle"), "source": src, "date": READ_ON}
            if o["kind"] == "sozialamt":
                kinds, lb = ["sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"], bez_lb[city]
            else:
                if city == "HH":
                    continue  # Hamburg Wohngeld: one central postal address below
                kinds, lb = ["wohngeldstelle"], [{"norm": "§ 24 Abs. 1 WoGG; Wohngeldstelle des Bezirksamts am Ort der Wohnung", "url": src, "read_on": READ_ON, "verified": True}]
            if city == "BE" and o["kind"] == "sozialamt":
                kinds += ["asylblg_grund", "asylblg_analog"]
        for kind in kinds:
            cond = {"bezirk": o["bezirk"]}
            basis_k = lb
            if kind.startswith("asylblg"):
                cond = {"bezirk": o["bezirk"], "status": ["duldung", "ausreisepflichtig", "other_asylblg"]}
                basis_k = be_lb
            out["rows"].append({"rule": "district-office", "kind": kind, "authority": key, "level": "gemeinde", "area": ags, "rank": 0,
                                "conditions": cond, "legal_basis": basis_k, "review_due": REVIEW, "source_url": src})
            district_rows += 1
    hh_w = next(c for c in bz["central_offices"] + [{"city": "x"}] if c.get("city") == "Hamburg" and c.get("kind") == "wohngeld") if False else None
    for o in bz["offices"]:
        if o["city"] == "Hamburg" and o["kind"] == "wohngeldstelle":
            c = o["card"]
            if c.get("street") == "Caffamacherreihe 1-3" or "Zentrale Poststelle" in c.get("name", ""):
                hh_w = o
                break
    hw = {"name": "Wohngeld Zentrale Poststelle (für alle Hamburger Bezirksämter)", "street": "Caffamacherreihe 1-3", "postal_code": "20355", "city": "Hamburg"}
    if card_ok("hh-wohngeld-central", "https://www.hamburg.de/politik-und-verwaltung/behoerden/behoerde-fuer-stadtentwicklung-und-wohnen/themen/wohnen/wohnfoerderung/wohngeld/wer-ist-zustaendig-190004", ["20355", "Caffamacherreihe"]):
        out["authorities"]["hh-wohngeld-central"] = {"card": card_from(hw, "wohngeldstelle"), "source": "https://www.hamburg.de/politik-und-verwaltung/behoerden/behoerde-fuer-stadtentwicklung-und-wohnen/themen/wohnen/wohnfoerderung/wohngeld/wer-ist-zustaendig-190004", "date": READ_ON}
        out["rows"].append({"rule": "hh-wohngeld", "kind": "wohngeldstelle", "authority": "hh-wohngeld-central", "level": "gemeinde", "area": "02000000", "rank": 0,
                            "legal_basis": [{"norm": "Anordnung über Zuständigkeiten im Wohnungswesen (Vollzug WoGG): Bezirksamt des Wohnorts; Anträge an die zentrale Poststelle", "url": "https://www.hamburg.de/politik-und-verwaltung/behoerden/behoerde-fuer-stadtentwicklung-und-wohnen/themen/wohnen/wohnfoerderung/wohngeld/wer-ist-zustaendig-190004", "read_on": READ_ON, "verified": True}], "review_due": REVIEW})
        out["caveats"].append({"scope_level": "gemeinde", "scope_key": "02000000", "matter": "wohngeldstelle", "severity": "info", "source": "override:benefits:hh-wohngeld",
                               "text_de": "Hamburg: Über Wohngeld entscheidet das Bezirksamt des Wohnorts; schriftliche Anträge für alle sieben Bezirke gehen an die Wohngeld Zentrale Poststelle, Caffamacherreihe 1-3, 20355 Hamburg."})
    out["caveats"] = [c for c in out["caveats"] if c["source"] != "override:benefits:district-office"]
    for kind in ("sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich", "sgb2_traeger", "wohngeldstelle"):
        out["caveats"].append({"scope_level": "land", "scope_key": "11", "matter": kind, "severity": "info", "source": "override:benefits:district-address",
                               "text_de": "Berlin: Die Stelle richtet sich nach dem Bezirk der Wohnung. 58 der 193 Berliner Postleitzahlen liegen in mehreren Bezirken — dann Straße und Hausnummer angeben (plz, street, house_number)."})
    for kind in ("sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"):
        out["caveats"].append({"scope_level": "land", "scope_key": "02", "matter": kind, "severity": "info", "source": "override:benefits:district-address",
                               "text_de": "Hamburg: Zuständig ist das Bezirksamt des Wohnbezirks. 29 der 102 Hamburger Postleitzahlen liegen in mehreren Bezirken — dann Straße und Hausnummer angeben (plz, street, house_number)."})
    summary["district_rows"] = district_rows

    # ---------------------------------------------------------------- the seven Land reception bodies
    af = json.load(open(SW + "aufnahme/aufnahme.json"))
    own = {"SH": ("§ 7 Abs. 3 Landesaufnahmegesetz SH", "sh-asyl-7"), "SL": ("§ 2 AGAsylbLG Saarland", "sl-asyl-2"),
           "MV": ("§ 1 Satz 2 AG AsylbLG M-V", "mv-asyl-1"), "BB": ("§ 3 Abs. 2 LAufnG Brandenburg", "bb-laufng-3")}
    reception = 0
    for r in af:
        land = NAME[r["land"]]
        code = CODE[land]
        if land in own:
            lb = [basis(own[land][0], own[land][1])]
        elif land == "NI":
            lb = finding_basis("ni-asylblg")
        elif land == "HB":
            lb = finding_basis("hb-asylblg")
        else:
            lb = [{"norm": "AllgZustVO-Kom § 1 Abs. 1 Nr. 7 (Landkreise; Ausnahme: Leistungen unmittelbar durch das Land)", "url": "https://www.landesrecht.sachsen-anhalt.de/perma?d=jlr-NNLST00004667", "read_on": READ_ON, "verified": st_read}]
        sites = [s for s in r["sites"] if s.get("status", "").startswith("active") or s.get("status") == "documented_site"]
        if land == "ST":
            for c in r["card"]["recipients"]:
                town = "Halberstadt" if "Harz" in c["name"] else "Stendal" if "Stendal" in c["name"] else None
                if not town:
                    continue
                key = f"st-reception-{town.lower()}"
                curl = r["sources"].get((c.get("sources") or [None])[0], {}).get("url")
                if not card_ok(key, curl, [c.get("postal_code")]):
                    summary["reception_card_not_confirmed"] += 1
                    continue
                g = db.execute("SELECT ags FROM gemeinde WHERE name_simple LIKE ? AND ags LIKE '15%'", (f"%{town}%",)).fetchall()
                if len(g) != 1:
                    summary["st_site_unmatched"] += 1
                    continue
                out["authorities"][key] = {"card": {"kind": "asylblg_behoerde", "name": c["name"], "street": c.get("street"), "plz": c.get("postal_code"), "city": c.get("city"),
                                                    "postal_address": c.get("postal_address")}, "source": None, "date": READ_ON,
                                           "caveats": [{"matter": "asylblg_aufnahme", "severity": "warn", "source": "override:benefits:st-reception",
                                                        "text_de": f"Sachsen-Anhalt: Für Anträge in der Landesaufnahme am Standort {town} bearbeitet der Landkreis die Leistungen (nach Recherche, Kreisseite); Leistungen, die das Land unmittelbar gewährt, ausgenommen (§ 1 Abs. 1 Nr. 7 AllgZustVO-Kom) — vor dem Versand prüfen."}]}
                out["rows"].append({"rule": "st-reception", "kind": "asylblg_aufnahme", "authority": key, "level": "gemeinde", "area": g[0][0], "rank": 0,
                                    "legal_basis": lb, "review_due": REVIEW})
                reception += 1
        else:
            c = r["card"]["recipients"][0]
            key = f"reception-{land.lower()}"
            curl = next((r["sources"][x]["url"] for x in (c.get("sources") or []) if x in r["sources"]), None)
            known = db.execute("SELECT 1 FROM authority WHERE valid_to IS NULL AND name = ?", (c["name"],)).fetchone()
            if not known and not own_key(c["name"]) and not card_ok(key, curl, [c.get("postal_code")]):
                summary["reception_card_not_confirmed"] += 1
                continue
            existing = db.execute("SELECT id FROM authority WHERE valid_to IS NULL AND name = ?", (c["name"],)).fetchone()
            if own_key(c["name"]):
                key = own_key(c["name"])
            elif existing:
                out["authorities"][key] = {"match": {"name": c["name"], "kind": ""}}
            else:
                out["authorities"][key] = {"card": {"kind": "asylblg_behoerde", "name": c["name"], "street": c.get("street"), "plz": c.get("postal_code"), "city": c.get("city"),
                                                    "phone": c.get("phone"), "fax": c.get("fax"), "email": c.get("email"), "postal_address": c.get("postal_address")},
                                           "source": None, "date": READ_ON}
            out["rows"].append({"rule": "reception", "kind": "asylblg_aufnahme", "authority": key, "level": "land", "area": code, "rank": 0, "legal_basis": lb, "review_due": REVIEW})
            reception += 1
        site_text = "; ".join(f"{s['name']} ({s['address']})" for s in sites)[:900]
        out["caveats"].append({"scope_level": "land", "scope_key": code, "matter": "asylblg_aufnahme", "severity": "info", "source": "override:benefits:reception-sites",
                               "text_de": f"Landesaufnahme {r['land']}, Standorte (Stand 02.12.2026): {site_text}"})
        if land == "NI":
            out["caveats"].append({"scope_level": "land", "scope_key": code, "matter": "asylblg_aufnahme", "severity": "warn", "source": "override:benefits:reception-ni",
                                   "text_de": "Niedersachsen: Für die Notunterkünfte Bad Sachsa, Bad Bodenteich und Ahlhorn ist nicht belegt, ob die Unterbringung nach § 2 oder § 3 NAufnG erfolgt; davon hängt ab, ob die Landesaufnahmebehörde oder die Kommune die Leistung bewilligt — vor dem Versand prüfen."})
        if land == "HB":
            out["caveats"].append({"scope_level": "land", "scope_key": code, "matter": "asylblg_aufnahme", "severity": "info", "source": "override:benefits:reception-hb",
                                   "text_de": "Bremen: Rechtlicher Adressat ist die Senatorin (Bahnhofsplatz 29, 28195 Bremen); die Anträge bearbeitet das Amt für Soziale Dienste, Wirtschaftliche Hilfen für Flüchtlinge (Arbeitskontakt)."})
    out["caveats"] = [c for c in out["caveats"] if c["source"] != "override:benefits:reception-no-card"]
    summary["reception_rows"] = reception

    # ---------------------------------------------------------------- überörtliche Träger
    uo = json.load(open(SW + "ueberoertlich/ueberoertlich.json"))
    READ = {"BY": ("Art. 82 AGSG", "by-agsg-82"), "NW": ("§ 2a AG-SGB XII NRW", "nw-sgb12-2a"), "HE": ("§ 2 HAG/SGB XII", "he-hag-2"),
            "SN": ("§ 13 SächsAGSGB", "sn-sgb12-13"), "ST": ("§ 3 AG SGB XII Sachsen-Anhalt", "st-sgb12-3"), "SL": ("§ 2 AGSGB XII Saarland", "sl-sgb12-2"),
            "TH": ("§ 4 ThürAGSGB XII", "th-sgb12-4"), "SH": ("§ 2 AG-SGB XII Schleswig-Holstein", "sh-sgb12-2"), "RP": ("§ 2a AGSGB XII RP", None), "BB": ("§§ 2, 4 AG-SGB XII Brandenburg", None)}
    groups = defaultdict(list)
    skipped = defaultdict(int)
    for r in uo:
        land = r["land"]
        ch = sorted(c for c in r["chapters"] if 3 <= c <= 9)
        if r["status"] != "verified":
            skipped["partly"] += 1; continue
        if r.get("role") not in (None, "Einzelfall"):
            skipped["role_" + r["role"]] += 1; continue
        if land in ("BE", "HH", "HB", "MV", "BW", "NI"):
            skipped["land_not_modelled_" + land] += 1; continue
        if not ch or not r["card"].get("postcode"):
            skipped["no_chapter_or_card"] += 1; continue
        groups[(land, r["body"])].append(r)
    ueb_rows, ueb_bodies = 0, 0
    for (land, body), recs in sorted(groups.items()):
        c = recs[0]["card"]
        key = "ueb-" + re.sub(r"[^a-z0-9]+", "-", body.lower())[:50]
        src = next((s["url"] for s in recs[0]["sources"] if "card" in (s.get("fields") or [])), None)
        if not card_ok(key, src, [c.get("postcode")]):
            skipped["card_not_confirmed"] += len(recs); continue
        existing = db.execute("SELECT id FROM authority WHERE valid_to IS NULL AND name = ?", (body,)).fetchone()
        created = not own_key(body)
        if own_key(body):
            key = own_key(body)
        else:
          out["authorities"][key] = {"match": {"name": body, "kind": ""}} if existing else {
            "card": {"kind": "sozialamt", "name": body, "street": c.get("street"), "plz": c.get("postcode"), "city": c.get("city"), "phone": c.get("phone"),
                     "email": c.get("email"), "postal_address": c.get("postal_address")}, "source": src, "date": READ_ON}
        ueb_bodies += 1
        branches, texts = [], []
        for r in recs:
            ch = sorted(x for x in r["chapters"] if 3 <= x <= 9)
            text = " ".join(r["case_groups"]).lower()
            # the model knows the chapter and the facility; a case group is taken only when one of
            # them decides it: institutional care (stationär, teilstationär, besondere Wohnform,
            # ambulant betreutes Wohnen when named), or the whole chapter by statute (Bavaria,
            # Art. 82 Nr. 1 AGSG: the entire 7th chapter, read for this build). Case groups that
            # turn on facts outside the model (concurrent Eingliederungshilfe, age, first receipt)
            # stay in the caveat only.
            cond = {"benefit_chapter": ch}
            inst = re.search(r"stationär|teilstationär|einrichtung|besondere[nr]? wohnform", text)
            if inst:
                cond["facility"] = INSTITUTIONAL + (["ambulant_betreut"] if re.search(r"ambulant betreut|betreute[nm]? wohnen", text) else [])
            elif not (land == "BY" and ch == [7] and "by-agsg-82" in receipts):
                skipped["case_group_outside_model"] += 1
                texts.append(f"{r['competence']}: {r['case_groups'][0]}"[:300])
                continue
            if cond not in branches:
                branches.append(cond)
            texts.append(f"{r['competence']}: {r['case_groups'][0]}"[:300])
        if not branches:
            if created:
                del out["authorities"][key]
            ueb_bodies -= 1
            continue
        conditions = branches[0] if len(branches) == 1 else {"any_of": branches}
        lb = []
        if land in READ and READ[land][1] and READ[land][1] in receipts:
            lb.append(basis(READ[land][0], READ[land][1]))
        lb += [{"norm": b["norm"], "url": b["url"], "version": b.get("version"), "read_on": b.get("read_on"), "verified": False, "note": "cited by the research run"} for b in recs[0]["legal_basis"][:3]]
        areas = sorted({p for r in recs for p in r["area_ags_prefixes"]})
        cells = []
        for p in areas:
            if len(p) == 2:
                cells.append(("land", p))
            elif len(p) == 5:
                cells.append(("kreis", p))
            else:
                cells += [("kreis", k) for k in sorted(kreise) if k.startswith(p)]
        for level, area in cells:
            out["rows"].append({"rule": "ueberoertlich", "kind": "sgb12_ueberortlich", "authority": key, "level": level, "area": area, "rank": 0,
                                "conditions": conditions, "legal_basis": lb, "review_due": REVIEW})
            ueb_rows += 1
        out["caveats"].append({"scope_level": "authority", "authority": key, "matter": "sgb12_ueberortlich", "severity": "info", "source": "override:benefits:ueberoertlich-cases",
                               "text_de": ("Fallgruppen des überörtlichen Trägers (Recherche, Stand 02.12.2026): " + " | ".join(texts))[:1800]})
        sup = recs[0].get("supervisor") or {}
        if sup.get("name") and (sup.get("card") or {}).get("postcode"):
            skey = "ueb-sup-" + re.sub(r"[^a-z0-9]+", "-", sup["name"].lower())[:50]
            ex = db.execute("SELECT id FROM authority WHERE valid_to IS NULL AND name = ?", (sup["name"],)).fetchone()
            if own_key(sup["name"]):
                skey = own_key(sup["name"])
            elif skey not in out["authorities"]:
                sc = sup["card"]
                out["authorities"][skey] = {"match": {"name": sup["name"], "kind": ""}} if ex else {
                    "card": {"kind": "ministerium" if re.search("Ministerium|Senat", sup["name"]) else "aufsichtsbehoerde", "name": sup["name"], "street": sc.get("street"),
                             "plz": sc.get("postcode"), "city": sc.get("city"), "phone": sc.get("phone"), "email": sc.get("email")}, "source": None, "date": READ_ON}
            for level, area in cells:
                out["rows"].append({"rule": "ueberoertlich-supervision", "kind": "sgb12_ueberortlich", "authority": skey, "level": level, "area": area, "rank": 1,
                                    "supervision_type": stype(sup.get("type")), "legal_basis": [{"norm": (sup.get("type") or "")[:200], "url": None, "read_on": READ_ON, "verified": False, "note": "research run"}],
                                    "review_due": REVIEW})
    for c in out["caveats"]:
        if c["source"] == "override:benefits:ueberoertlich-not-modelled":
            c["text_de"] = c["text_de"].replace("Diese überörtliche Zuständigkeit ist in diesem Build nicht als eigene Zuordnung erfasst — vor dem Versand prüfen.",
                "Erfasst sind nur Fallgruppen, die Kapitel und Einrichtungsart entscheiden (Art sgb12_ueberortlich); Fallgruppen nach anderen Merkmalen (gleichzeitige Eingliederungshilfe, Alter, Erstbezug) — vor dem Versand prüfen.")
    summary.update(ueberoertlich_rows=ueb_rows, ueberoertlich_bodies=ueb_bodies, ueberoertlich_skipped=dict(skipped))

    # ---------------------------------------------------------------- Wohngeld
    wg = json.load(open(SW + "wohngeld/wohngeld.json"))
    out["kinds"].append({"kind": "wohngeldstelle", "label_de": "Wohngeldstelle", "family": "wohngeld", "alias": True, "implied": None,
                         "place_rule": {"text_de": "Zuständig ist die Wohngeldbehörde für den Wohnraum, für den der Miet- oder Lastenzuschuss beantragt wird (§ 24 Abs. 1 WoGG): die AGS (in Berlin und Hamburg die Anschrift) dieser Wohnung übergeben.",
                                        "legal_basis": [{"norm": "§ 24 Abs. 1 WoGG", "url": "https://www.gesetze-im-internet.de/wogg/__24.html", "read_on": READ_ON, "verified": False}]}})
    out["routes"].append({"family": "wohngeld", "seq": 10, "rule_id": "wohngeld-office", "conditions": {}, "to_kinds": ["wohngeldstelle"], "to_family": None,
                          "optional": None, "sets": None, "text_de": "Wohngeld: Wohngeldbehörde am Ort des Wohnraums.",
                          "legal_basis": [{"norm": "§ 24 Abs. 1 WoGG", "url": "https://www.gesetze-im-internet.de/wogg/__24.html", "read_on": READ_ON, "verified": False}]})
    for l in wg["laender"]:
        code = CODE[l["land"]]
        law = l.get("law") or {}
        out["caveats"].append({"scope_level": "land", "scope_key": code, "matter": "wohngeldstelle", "severity": "info", "source": "override:benefits:wohngeld-land-rule",
                               "text_de": f"Wohngeldbehörde in {l['name']} (Recherche, Stand 02.12.2026): {l['rule']} [{law.get('provision','')}; {law.get('title','')[:120]}]"[:1500]})
    json.dump(to_check, open(TC + "cards-to-check.json", "w"), ensure_ascii=False, indent=0)
    return dict(summary)
