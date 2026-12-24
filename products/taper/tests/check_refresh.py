"""Verify a register rebuilt with the 23 December 2026 PVOG refresh.

Usage: python3 tests/check_refresh.py --binary /path/to/sntiq-taper --db /path/to/atlas.db
"""
import argparse
import json
import pathlib
import sqlite3
import sys

from check_benefits import ask
from check_local_offices import EMPTY


def trade(db, binary, path):
    missing = db.execute(EMPTY, ("gewerbeamt",)).fetchall()
    if missing:
        yield f"{len(missing)} municipalities without a trade office, including {missing[:3]}"
    # These are general administrative contacts. The service under § 14 GewO does
    # not establish a department, permit authority or filing channel.
    for ags, name in [
        ("03151006", "Samtgemeinde Isenbüttel"),
        ("05124000", "Stadt Wuppertal"),
        ("06415000", "Stadt Hanau"),
        ("07131014", "Verbandsgemeindeverwaltung Bad Breisig"),
        ("08127025", "Stadt Gaildorf"),
        ("10042115", "Gemeinde Perl"),
        ("12060034", "Amt Biesenthal-Barnim"),
        ("13071002", "Amt Treptower Tollensewinkel"),
        ("14521080", "Gemeinde Zschorlau"),
        ("14523230", "Stadt Schöneck/Vogtl."),
        ("14627340", "Gemeinde Röderaue"),
        ("15090003", "Verbandsgemeinde Seehausen (Altmark)"),
        ("16074037", "Saale-Holzland-Kreis"),
    ]:
        route = f"/resolve/competence?place_id=place:ags:{ags}&kind=gewerbeamt"
        data = ask(binary, path, route)
        office = data.get("resolved") or {}
        if data.get("status") != "ok" or office.get("name") != name:
            yield f"{route} expected {name}, got {data.get('status')} {office.get('name')}"
            continue
        relation = data["assignments"][0]
        evidence = relation["evidence"][0]
        review = evidence.get("territory_review", {})
        if (review.get("scope") != "Gewerbeanzeige (§ 14 GewO)" or "§" not in review.get("norm", "")
                or not review.get("authority_directory", "").startswith("https://www.destatis.de/")
                or not evidence["source_url"].startswith("https://")
                or "department_or_filing_address" not in evidence["does_not_establish"]
                or "administration_contact" not in {f["code"] for f in relation["unresolved_facts"]}):
            yield f"{route} missing evidence for a general contact"
        plain = ask(binary, path, f"/resolve/authority?ags={ags}&kind=gewerbeamt")
        if not any("allgemeinen Kontaktdaten" in v["text_de"] for v in plain.get("caveats", [])):
            yield f"{route} missing general contact caveat"
    # Eisenberg has kept its own office, unlike Hainspitz in the same district.
    data = ask(binary, path, "/resolve/authority?ags=16074018&kind=gewerbeamt")
    if (data.get("resolved") or {}).get("name") != "Stadtverwaltung Eisenberg - Gewerbebehörde":
        yield "Eisenberg lost its municipal office"


def contacts(binary, path):
    # Compare PVOG detail with the independent administration directory.
    # Brandis now publishes an office mailbox that the early fallback obscured.
    for ags, kind, email, general in [
        ("14729070", "buergeramt", "ema@stadt-brandis.de", "verwaltung@stadt-brandis.de"),
        ("14729070", "standesamt", None, "verwaltung@stadt-brandis.de"),
        ("05166036", "standesamt", None, "info@stadt-willich.de"),
        ("06531011", "buergeramt", None, "info@lich.de"),
    ]:
        route = f"/resolve/authority?ags={ags}&kind={kind}"
        result = ask(binary, path, route)
        office = result.get("resolved") or {}
        body = office.get("body") or {}
        contact = body.get("administration") or {}
        if (office.get("email") != email or contact.get("email") != general
                or "General" not in contact.get("note", "") or not office.get("street")):
            yield f"{route} expected office {email} and administration {general}, got {office.get('email')} and {contact.get('email')}"
        if not email and "mail" in body.get("evidence", []):
            yield f"{route} the general mailbox became evidence for itself"
        if email and any("keine Anschrift" in v["text_de"] for v in result.get("caveats", [])):
            yield f"{route} still has a missing-address warning after the refresh"


def bavaria(db, binary, path):
    # BayernPortal service 386090325448 and the district's own service page.
    # A card may legitimately be the Sozialamt or immigration office as well.
    districts = {
        "09163": 13216, "09172": 15652, "09173": 15806, "09179": 16042,
        "09275": 19905, "09276": 19584, "09371": 13854, "09375": 9053,
        "09475": 16907, "09479": 12837, "09573": 9228, "09764": 18487,
        "09773": 16860, "09574": 13913, "09679": 13073,
    }
    for kreis, expected in districts.items():
        rows = db.execute("""
            SELECT g.ags, k.kind, group_concat(DISTINCT a.id) FROM gemeinde g
            CROSS JOIN (SELECT 'asylblg_behoerde' AS kind UNION ALL SELECT 'asylblg_grund'
                        UNION ALL SELECT 'asylblg_analog') k
            LEFT JOIN competence c ON c.area IN (g.ags,g.kreis_ags) AND c.kind=k.kind AND c.rank=0
            LEFT JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
            WHERE g.kreis_ags=? AND coalesce(g.kind,'') NOT LIKE '%(unbewohnt)%'
            GROUP BY g.ags,k.kind ORDER BY 1,2
        """, (kreis,)).fetchall()
        bad = [r for r in rows if r[2] != str(expected)]
        if not rows or bad:
            yield f"{kreis} expected original card {expected}, failures {len(bad)}, example {bad[:1]}"
            continue
        route = f"/resolve/competence?place_id=place:ags:{rows[0][0]}&kind=asylblg_grund&facility=none"
        data = ask(binary, path, route)
        if data.get("status") != "ok":
            yield f"{route} expected ok, got {data.get('status')}"
            continue
        proof = data["assignments"][0]["evidence"][0].get("territory_review", {})
        if proof.get("leika") != "99107029017000" or proof.get("kreis") != kreis:
            yield f"{route} missing the district review"
        if kreis in ("09179","09276","09475","09574","09679") and not proof.get("service_contact", {}).get("email"):
            yield f"{route} missing the service mailbox"
    # Today's review of the district cannot advance the day the municipality
    # was last observed in PVOG. Only a sampled member was queried in December.
    for kreis, expected_count in [("09173", 20), ("09773", 26)]:
        old = db.execute("""
            SELECT area,kind,derivation FROM competence WHERE rank=0 AND source='pvog'
              AND source_ref LIKE 'L100042.LB.26624@%' AND area LIKE ? AND observed_on='2026-06-10'
              AND kind IN ('asylblg_behoerde','asylblg_grund','asylblg_analog') ORDER BY 1,2
        """, (kreis + "%",)).fetchall()
        if len(old) != expected_count * 3 or any("bayernportal_asyl_review" not in r[2] for r in old):
            yield f"{kreis} district review missing on older PVOG observations"
            continue
        route = f"/resolve/competence?place_id=place:ags:{old[-1][0]}&kind=asylblg_grund&facility=none"
        evidence = ask(binary, path, route)["assignments"][0]["evidence"][0]
        if (evidence["observed_on"] != "2026-06-10"
                or evidence.get("territory_review", {}).get("reviewed_on") != "2026-12-23"):
            yield f"{route} cannot distinguish observation from review"
    # Unterallgäu lists two sites for SG 12. Its AsylbLG schedule and
    # building directory point to building 1, not the care support centre.
    for kreis, expected in [("09778", {23392}), ("09271", {17944, 17966})]:
        actual = {r[0] for r in db.execute("""
            SELECT DISTINCT authority_id FROM competence c JOIN authority a ON a.id=c.authority_id
            WHERE c.area LIKE ? AND a.valid_to IS NULL AND c.kind='asylblg_behoerde' AND c.rank=0
        """, (kreis + "%",))}
        if actual != expected:
            yield f"{kreis} expected {expected}, got {actual}"
    for matter in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog"):
        n = db.execute("""
            SELECT count(*), count(DISTINCT g.ags), sum(c.authority_id=23392)
            FROM competence c JOIN gemeinde g ON c.area=g.ags WHERE g.kreis_ags='09778'
              AND c.rank=0 AND c.level='gemeinde' AND c.kind=?
        """, (matter,)).fetchone()
        if n != (52, 52, 52):
            yield f"Unterallgäu {matter} needs the main building for 52 inhabited municipalities"
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:09778111&kind={matter}")
        review = r["assignments"][0]["evidence"][0].get("territory_review", {})
        card = r.get("resolved") or {}
        if (card.get("street") != "Bad Wörishofer Str. 33" or "Postfach 13 62" not in (card.get("postal_address") or "")
                or "Pflegestützpunkt" not in review.get("scope", "")):
            yield f"Unterallgäu {matter} should distinguish visits, postal address and other duties of SG 12"


def bergstrasse(db, binary, path):
    seen = set()
    for numbers, label, mail, street, city, post in [
            ((2, 6, 11, 14, 16, 22), "Bergstraße", "heppenheim", "Walther-Rathenau-Straße 2",
             "Heppenheim", "Postfach 1141, 64629 Heppenheim"),
            ((1, 4, 7, 8, 9, 12, 15, 17, 18, 19, 21), "Odenwald", "moerlenbach", "Weinheimer Straße 50-50a",
             "Mörlenbach", "Postfach 1176, 64629 Heppenheim"),
            ((3, 5, 10, 13), "Ried", "buerstadt", "Industriestraße 14",
             "Bürstadt", "Postfach 1201, 64630 Heppenheim"),
            ((20,), "Viernheim", "viernheim", "Industriestraße 20-22",
             "Viernheim", "Postfach 1211, 64629 Heppenheim")]:
        for n in numbers:
            ags = f"06431{n:03}"
            url = f"/resolve/competence?place_id=place:ags:{ags}&kind="
            center = ask(binary, path, url + "jobcenter")
            branch = center.get("resolved") or {}
            source = (branch.get("contact_source") or {})
            if (center.get("status") != "ok" or branch.get("street") != street
                    or not branch.get("name", "").endswith("Jobcenter " + label)
                    or branch.get("postal_address") != post or branch.get("city") != city
                    or branch.get("email") != mail + "@neue-wege.org" or branch.get("legal_form") != "zkT"
                    or (branch.get("external_ids") or {}).get("ba_traeger") != "41502"
                    or not source.get("sha256") or not source.get("url", "").startswith("https://www.neue-wege.org/")):
                yield f"{ags} should use the directly published office of Jobcenter {label}"
            seen.add(branch.get("id"))
            parent = ask(binary, path, url + "sgb2_traeger")
            main = parent.get("resolved") or {}
            if (main.get("id") != 5016 or main.get("legal_form") != "zkT"
                    or main.get("postal_address") or main.get("email") != "info@neue-wege.org"
                    or (main.get("external_ids") or {}).get("ba_traeger") != "41502"):
                yield f"{ags} should keep the common SGB II provider without a branch mailbox"
    if len(seen) != 4 or 5016 in seen:
        yield "Kreis Bergstraße needs four distinct branches in addition to the provider"


def published_providers(db, binary, path):
    # The source PDF literally prints five "Postfach null" entries on pages
    # 27, 58, 60, 65 and 68. Do not invent a number or a large recipient.
    for table in ("authority", "ba_contact"):
        if db.execute(f"SELECT count(*) FROM {table} WHERE lower(postal_address) LIKE '%postfach null%'").fetchone()[0]:
            yield f"{table} still contains a placeholder post box"
    if db.execute("""
        SELECT count(*) FROM ba_contact WHERE number IN ('25704','37710','38340','41508','43102')
        AND postal_address IS NULL
    """).fetchone()[0] != 5:
        yield "invalid BA box must remain absent in the BA directory"
    for number, line, mailbox in [
        ("25706", "05931441448", "arbeit@emsland.de"),
        ("03706", "03366354551", "jobcenter@l-os.de"),
        ("03604", "03984701152", "jobcenter@uckermark.de"),
        ("41110", "066160068000", "kreisjobcenter@landkreis-fulda.de"),
        ("22444", "04462868400", None),
        ("38340", "0291940", "jobcenter@hochsauerlandkreis.de"),
        ("37548", "023613067150", None),
        ("45902", "0611312389", None),
        ("39148", "0202747630", None),
        ("37102", "02084552900", "jobcenter@muelheim-ruhr.de"),
        ("36748", "02514929292", "jobcenter@stadt-muenster.de"),
    ]:
        ags = db.execute("""
            SELECT min(area) FROM competence WHERE source_ref=? AND kind='jobcenter'
            AND rank=0 AND derivation LIKE '%ba_after_pvog_withdrawal%'
        """, ('traeger:' + number,)).fetchone()[0]
        for kind in ("jobcenter", "sgb2_traeger"):
            route = f"/resolve/competence?place_id=place:ags:{ags}&kind={kind}"
            data = ask(binary, path, route)
            card = data.get("resolved") or {}
            source = card.get("contact_source") or {}
            directory = (card.get("ba_provider") or {}).get("contact") or {}
            facts = {f["code"] for a in data.get("assignments", []) for f in a["unresolved_facts"]}
            if (data["status"] != "ok" or card.get("resolution_level") != "provider"
                    or card.get("external_ids", {}).get("ba_traeger") != number or "local_branch" not in facts
                    or "".join(c for c in card.get("phone") or "" if c.isdigit()) != line
                    or card.get("email") != mailbox or directory.get("phone") or directory.get("email")
                    or not directory.get("issued_on") or not source.get("url", "").startswith("https://")
                    or "phone" not in source.get("fields", []) or ("email" in source["fields"]) != bool(mailbox)
                    or bool(source.get("sha256")) != (number != "39148")
                    or not any("Trägerkontakt" in note["text_de"] for note in data.get("caveats", []))):
                yield f"{route} needs the published contact for {number}, separate from BA data and local branches"
            if number == "38340" and (directory.get("postal_address") or "59929 Brilon" not in (card.get("postal_address") or "")
                                      or card.get("city") != "Meschede"):
                yield f"{route} must distinguish HSK postal and visitor addresses"
    reachable = db.execute("""
        SELECT count(DISTINCT area) FROM competence c JOIN authority a ON a.id=c.authority_id
        WHERE c.rank=0 AND c.kind='jobcenter' AND c.derivation LIKE '%ba_after_pvog_withdrawal%'
        AND a.phone IS NOT NULL AND a.valid_to IS NULL
    """).fetchone()[0]
    if reachable != 203:
        yield f"expected 203 reachable providers by place, got {reachable}"


def providers(db, binary, path):
    yield from published_providers(db, binary, path)
    yield from bergstrasse(db, binary, path)
    # These branches disappeared from PVOG. The BA publishes a single
    # responsible provider, with a matching number, for each of the 203 places.
    for ags, number, city in [
        ("03454001", "25706", "Meppen"),
        ("06631002", "41110", "Fulda"),
        ("12067024", "03706", "Beeskow"),
        ("08226013", "62404", "Heidelberg"),
        ("01003000", "13502", "Lübeck"),
    ]:
        for kind in ("jobcenter", "sgb2_traeger"):
            route = f"/resolve/competence?place_id=place:ags:{ags}&kind={kind}"
            data = ask(binary, path, route)
            card = data.get("resolved") or {}
            facts = {f["code"] for a in data.get("assignments", []) for f in a["unresolved_facts"]}
            if (data["status"] != "ok" or card.get("resolution_level") != "provider"
                    or card.get("external_ids", {}).get("ba_traeger") != number
                    or card.get("city") != city or "local_branch" not in facts
                    or not card.get("street") or card.get("ba_provider", {}).get("contact", {}).get("city") != city):
                yield f"{route} expected provider {number} in {city} with an unresolved local branch"
    stale = db.execute("""
        SELECT count(*) FROM authority a JOIN competence c ON c.authority_id=a.id
        JOIN caveat v ON v.scope_level='authority' AND v.scope_key=cast(a.id AS TEXT)
        WHERE c.rank=0 AND c.kind IN ('jobcenter','sgb2_traeger') AND a.valid_to IS NULL
        AND v.text_de LIKE '%führt diese Stelle nicht mehr%'
    """).fetchone()[0]
    if stale:
        yield f"{stale} withdrawn Jobcenter or SGB II assignments are still active"
    replaced = db.execute("""
        SELECT c.area,c.kind FROM competence c JOIN authority a ON c.authority_id=a.id
        JOIN gemeinde g ON c.area=g.ags
        JOIN ba_single_district s ON s.kreis_ags=g.kreis_ags
        JOIN authority_external_id e ON e.authority_id=a.id AND e.value=s.number AND e.scheme='ba_traeger'
        JOIN ba_contact d ON d.number=e.value
        WHERE c.derivation LIKE '%ba_after_pvog_withdrawal%' AND c.kind IN ('jobcenter','sgb2_traeger')
        AND c.source='ba' AND a.source='ba' AND a.valid_to IS NULL AND c.rank=0
        AND c.source_ref='traeger:'||e.value AND a.street=d.street AND a.plz=d.plz
        AND (c.kind='jobcenter' OR c.legal_basis IS NOT NULL)
    """).fetchall()
    if len(replaced) != 406 or len(set(replaced)) != 406:
        yield f"expected 203 pairs with BA proof, found {len(replaced)} assignments"


def pritzwalk(db, binary, path):
    for ags in ("12070125", "12070316"):
        for kind, office, email in [("standesamt", "Standesamt", "standesamt@pritzwalk.de"),
                                    ("buergeramt", "Einwohnermeldeamt", "buergerservice@pritzwalk.de")]:
            route = f"/resolve/competence?place_id=place:ags:{ags}&kind={kind}"
            result = ask(binary, path, route)
            card = result.get("resolved") or {}
            if (result["status"] != "ok" or card.get("name") != "Stadt Pritzwalk - " + office
                    or card.get("email") != email or card.get("street") != "Marktstraße 39"):
                yield f"{route} expected the department in Pritzwalk, got {card.get('name')}"
            elif ags == "12070125":
                proof = str(result["assignments"][0]["evidence"][0].get("territory_review", {}))
                if "grosspankow.de" not in proof or proof.count(".pdf") < 2:
                    yield f"{route} missing the agreement or its amendment"
    route = "/resolve/competence?place_id=place:ags:12070316&kind=wohngeldstelle"
    result = ask(binary, path, route)
    intake = result.get("filing_offices", [])
    if (result["status"] != "ok" or result["resolved"]["id"] != 21034 or len(intake) != 1
            or intake[0].get("name") != "Stadt Pritzwalk - Bürgerservice"
            or intake[0].get("email") != "buergerservice@pritzwalk.de"
            or "pvog_oe" in intake[0].get("external_ids", {})
            or {a["function"] for a in result["assignments"]} != {"primary_office", "application_intake"}):
        yield f"{route} expected the city to take the application for the district"
    if db.execute("SELECT id FROM authority WHERE valid_to IS NULL AND trim(name) LIKE 'Test %'").fetchall():
        yield "a test office remains active"


def repeated_listings(db, binary, path):
    for ags, wanted in [("05113000", 3827), ("05334002", 4059), ("05966024", 4873)]:
        for kind in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog"):
            route = f"/resolve/competence?place_id=place:ags:{ags}&kind={kind}&facility=none"
            answer = ask(binary, path, route)
            if (answer.get("resolved") or {}).get("id") != wanted or answer["status"] != "ok":
                yield f"{route} expected the verified card {wanted}"
            elif not answer["assignments"][0]["evidence"][0].get("territory_review"):
                yield f"{route} cannot verify the selected unit"
    for ags, wanted in [("01054009", 2333), ("05122000", 20284), ("05124000", 20287)]:
        route = f"/resolve/competence?place_id=place:ags:{ags}&kind=wohngeldstelle"
        answer = ask(binary, path, route)
        if (answer.get("resolved") or {}).get("id") != wanted or answer["status"] != "ok":
            yield f"{route} expected one office {wanted}"
    # Separate branches survive, including a common address with two Standort numbers.
    for ags, kind, expected in [
        ("09178113", "buergeramt", {21420, 21421}),
        ("05158004", "wohngeldstelle", {20308, 20309}),
        ("05334002", "wohngeldstelle", {20384, 20385}),
    ]:
        ids = {x[0] for x in db.execute(
            "SELECT authority_id FROM competence WHERE kind=? AND area=? AND rank=0", (kind, ags))}
        if not expected <= ids:
            yield f"{ags} lost a real branch {expected - ids}"
        if ags == "05334002" and ids.intersection({20368, 20370, 20372, 20379, 20382, 20383, 20386, 20387}):
            yield f"Aachen still has repeated listings {sorted(ids)}"


def housing_contacts(binary, path):
    # The portal dropped these records. Contact fields below come from the
    # municipalities. None of the three general telephone numbers is a desk line.
    cases = [
        ("03451002", "Gemeinde Bad Zwischenahn - Wohngeldstelle", "Auf dem Hohen Ufer 20", None, None),
        ("05158032", "Stadt Velbert - Wohngeld", "Thomasstraße 1", "wohngeld@velbert.de", None),
        ("05334028", "Gemeinde Simmerath - Wohngeldstelle", "Rathaus 1",
         "wohngeldstelle@gemeinde.simmerath.de", "02473 607-100"),
        ("05570028", "Stadt Oelde - Fachdienst Soziales", "Ratsstiege 1", None, None),
        ("05758024", "Stadt Löhne - 50.3 - Wohngeld / Wohnungsbauförderung", "Oeynhausener Straße 41",
         "soziales@loehne.de", "05732 100-9735"),
        ("05770024", "Stadt Minden - Bereich Soziales - Wohngeld", "Großer Domhof 1+2",
         "wohngeld@minden.de", "+49 571 8911863"),
    ]
    for ags, name, street, email, fax in cases:
        route = f"/resolve/competence?place_id=place:ags:{ags}&kind=wohngeldstelle"
        result = ask(binary, path, route)
        card = result.get("resolved") or {}
        proof = (result.get("assignments") or [{"evidence": [{}]}])[0]["evidence"][0]
        if (result.get("status") != "ok" or card.get("name") != name or card.get("street") != street
                or card.get("email") != email or card.get("fax") != fax
                or proof.get("content_hash_status") != "recorded"
                or not (proof.get("territory_review") or {}).get("supporting_sources")):
            yield f"{route} expected the current municipal housing contact, got {result.get('status')} {card.get('name')}"
        if ags == "03451002" and "§ 7" not in str(proof.get("territory_review")):
            yield "Bad Zwischenahn lacks the evidence for its own decision"
    for ags in ["03451001", "03451004", "03451005", "03451007", "03451008"]:
        result = ask(binary, path, f"/resolve/authority?ags={ags}&kind=wohngeldstelle")
        if (result.get("resolved") or {}).get("id") != 3398:
            yield f"{ags} lost the district of Ammerland"


def administration_contacts(binary, path):
    # A contact published on an office page can also be the common inbox of
    # the whole administration. Do not lose the original field or its scope.
    for identifier, address, common in [(11718, "info@bendorf.de", True),
                                         (7620, "sozialverwaltung@pellenz.de", False),
                                         (6791, "ema@stadt-brandis.de", False)]:
        contact = ask(binary, path, f"/authorities/{identifier}")
        if (contact.get("email") != address
                or (contact.get("email_scope") == "administration") != common):
            yield f"{identifier} should distinguish an administration inbox from the office address"
    for ags, kind, email, street in [
        ("03457013", "gewerbeamt", "info@leer.de", None),
        ("08116071", "gewerbeamt", "stadt@wendlingen.de", None),
        ("08116079", "buergeramt", "gemeinde@lenningen.de", "Im Gänsacker 8"),
        ("08225109", "buergeramt", "stadt@wallduern.de", "Burgstraße 3"),
        ("08337060", "gewerbeamt", "info@jestetten.de", "Hombergstraße 2"),
        ("08416015", "standesamt", "info@gomaringen.de", "Lindenstraße 63"),
        ("08435052", "gewerbeamt", "gemeinde@salem-baden.de", None),
        ("09473134", "buergeramt", "info@grub-am-forst.de", None),
        ("12060198", "jugendamt", "kreisverwaltung@kvbarnim.de", None),
        ("12066052", "buergeramt", "info@calau.de", None),
    ]:
        route = f"/resolve/authority?ags={ags}&kind={kind}"
        result = ask(binary, path, route)
        card = result.get("resolved") or {}
        body = card.get("body") or {}
        contact = body.get("administration") or {}
        # Two identity-only offices acquired their own detail records in the
        # replay. Grub publishes the general inbox. Calau has a separate one.
        published = {"09473134": "info@grub-am-forst.de", "12066052": "meldeamt@calau.de"}.get(ags)
        if (card.get("email") != published or contact.get("email") != email
                or (not published and "mail" in body.get("evidence", []))
                or (card.get("email_scope") == "administration") != (published == email)):
            yield f"{route} expected published and administrative inboxes with the correct scope"
            continue
        if street and (contact.get("street") != street or not contact.get("street_source")):
            yield f"{route} obsolete administration address or missing provenance"
        source = contact.get("email_source") or {}
        if not source.get("url", "").startswith("https://") or len(source.get("sha256", "")) != 64:
            yield f"{route} no source for the general mail"
        if card["provenance"]["source"] == "destatis" and card.get("resolution_level") != "administration":
            yield f"{route} the general address has no scope"


def service_reviews(db, binary, path):
    # One Amt, two registry districts. Verify the former Plön-Land boundary,
    # the two separate municipalities and the exception in Ostholstein.
    cases = [("10042115", "standesamt", "Gemeinde Perl - Standesamt", "standesamt@perl-mosel.de")]
    ploen = db.execute("""
        SELECT count(*), count(DISTINCT authority_id) FROM competence
        WHERE source_ref='service:ploen' AND kind='standesamt' AND rank=0
    """).fetchone()
    if tuple(ploen) != (12, 1):
        yield f"Plön should have one registry office for twelve municipalities, got {tuple(ploen)}"
    for code in ("001", "009", "015", "017", "022", "032", "045", "053", "057",
                 "065", "067", "089"):
        cases.append(("01057" + code, "standesamt", "Stadt Plön - Standesamt", "standesamt@ploen.de"))
    cases.append(("01055007", "standesamt", "Stadt Eutin - Fachdienst Öffentliche Sicherheit, Standesamt",
                  "standesamt@eutin.de"))
    department = "Altmarkkreis Salzwedel - Sachgebiet SGB XII Asylbewerberleistungsgesetz"
    for ags, in db.execute("SELECT ags FROM gemeinde WHERE kreis_ags='15081' ORDER BY 1"):
        for kind in ("sgb12_kap3_ortlich", "sgb12_kap4"):
            cases.append((ags, kind, department, "sh@altmarkkreis.de"))
        for kind in ("sozialamt", "sgb12_kap5_9_ortlich"):
            cases.append((ags, kind, "Altmarkkreis Salzwedel - Sozialamt", None))
    for ags, kind, name, email in cases:
        route = f"/resolve/competence?place_id=place:ags:{ags}&kind={kind}"
        result = ask(binary, path, route)
        card = result.get("resolved") or {}
        if result.get("status") != "ok" or card.get("name") != name or card.get("email") != email:
            yield f"{route} expected {name} and {email}, got {result.get('status')} {card.get('name')}"
            continue
        proof = result["assignments"][0]["evidence"][0]
        review = proof.get("territory_review", {})
        if (proof["content_hash_status"] != "recorded" or not proof["source_url"].startswith("https://")
                or not review.get("supporting_sources") or review.get("area") != ags):
            yield f"{route} lacks the direct municipal sources"
        if name == department and (card.get("phone") != "03901 840 5201"
                                   or "altmarkkreis-salzwedel.de" not in (card.get("contact_source") or {}).get("url", "")):
            yield f"{route} old telephone or missing contact provenance"
    for ags, external in [("01055012", "L100012.OE.305859823"), ("01055041", "L100012.OE.305859823"),
                          ("01057009", "L100012.OE.252627793"), ("01057057", "L100012.OE.252627793")]:
        kind = "buergeramt" if ags.startswith("01057") else "standesamt"
        answer = ask(binary, path, f"/resolve/authority?ags={ags}&kind={kind}")
        if (answer.get("resolved") or {}).get("external_ids", {}).get("pvog_oe") != external:
            yield f"{ags} lost the unrelated {kind} assignment"


def asyl_departments(db, binary, path):
    # A payment office may be part of a larger department. Exact scopes and
    # separate towns prevent the parent from competing with its own desk.
    agencies = {
        "01059": {"L100012.OE.279839318": 123},
        "06533": {"L100001.OE.373938644": 19},
        "06535": {"L100001.OE.378057810": 19},
        "07132": {"L100039.OE.204345226": 118, "L100039.OE.259130692": 50},
        "07333": {"L100039.OE.229246027": 81},
        "07336": {"L100039.OE.254780655": 98, "L100039.OE.202030211": 23},
        "08237": {"L100022.OE.6063127": 16},
    }
    for kind in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog"):
        # Segeberg transferred general and analogous benefits to the towns
        # and Ämter in the district's name. Ellerau is run from Quickborn.
        segeberg = db.execute("""
            SELECT g.ags, count(a.id), min(b.body_key) FROM gemeinde g
            LEFT JOIN competence c ON c.area=g.ags AND c.level='gemeinde' AND c.rank=0 AND c.kind=?
            LEFT JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
            LEFT JOIN authority_body b ON b.authority_id=a.id
            WHERE g.kreis_ags='01060' GROUP BY g.ags
            HAVING count(a.id)<>1 OR min(b.body_key) IS NOT CASE
                WHEN g.ags='01060019' THEN '01056041'
                WHEN substr(g.ars,6,1)='5' THEN substr(g.ars,1,9) ELSE g.ags END
        """, (kind,)).fetchall()
        if segeberg:
            yield f"{kind} in Segeberg has {len(segeberg)} incorrect assignments, including {segeberg[0][0]}"
        for district, expected in agencies.items():
            observed = dict(db.execute("""
                SELECT coalesce(x.value, a.name), count(*) FROM competence c
                JOIN authority a ON a.id=c.authority_id
                LEFT JOIN authority_external_id x ON x.authority_id=a.id AND x.scheme='pvog_oe'
                WHERE c.kind=? AND c.level='gemeinde' AND c.rank=0 AND c.area BETWEEN ? AND ?
                  AND a.valid_to IS NULL GROUP BY 1
            """, (kind, district + "000", district + "999")))
            if observed != expected:
                yield f"{kind} in {district} should identify {expected}, got {observed}"
        # § 3 LAufnG (Brandenburg) distinguishes the district from an Amt
        # and a municipality. Reception centres remain a separate inquiry.
        bad = db.execute("""
            SELECT g.ags FROM gemeinde g LEFT JOIN competence c
              ON c.kind=? AND c.level='gemeinde' AND c.area=g.ags AND c.rank=0
            LEFT JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
            LEFT JOIN authority_body b ON b.authority_id=a.id
            WHERE g.ags LIKE '12%' GROUP BY g.ags
            HAVING count(a.id)<>1 OR count(b.body_key)<>1 OR
              min(b.body_key)<>CASE WHEN g.kreis_ags<'12060' THEN g.ags ELSE g.kreis_ags END
        """, (kind,)).fetchall()
        if bad:
            yield f"{kind} in Brandenburg has {len(bad)} wrong or unverified bodies including {bad[0][0]}"
    for ags, name, law, social in [("01060006", "Amt Trave-Land", "3075", "3080"),
                                   ("01060063", "Stadt Norderstedt - Sozialhilfe", "3076", "3079")]:
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{ags}&kind=asylblg_analog")
        if (r.get("resolved") or {}).get("name") != name:
            yield f"{ags} should be assigned to {name} for analogous benefits"
            continue
        review = r["assignments"][0]["evidence"][0].get("territory_review") or {}
        urls = [s.get("url", "") for s in [review.get("source", {}), *review.get("supporting_sources", [])]]
        if ("im Namen des Kreises" not in review.get("scope", "") or
                not all(any("ObjID=" + code in url for url in urls) for code in (law, social))):
            yield f"{ags} lacks the two applicable delegation statutes"
    for district, label, address, mail in [
        ("08237", "Landratsamt Freudenstadt", "Wittlensweilerstraße 3", None),
        ("12060", "Ausländerbetreuung", "Am Markt 1", "auslaenderbetreuung@kvbarnim.de"),
        ("12061", "Leistung und Unterbringung", "Beethovenweg 14", "ami-leistung@dahme-spreewald.de"),
        ("12063", "Asylangelegenheiten", "Friedrich-Ebert-Ring 92b", None),
        ("12064", "Sonstige soziale Hilfen", "Eichendamm 14", "sozialamt@landkreismol.de"),
        ("12067", "Soziale Leistungen für Asylbewerber", "Liebknechtstraße 13", "integration@l-os.de"),
        ("12068", "Team Leistungssachbearbeitung", "Alt Ruppiner Allee 43", None),
        ("12072", "Sonstige soziale Hilfen", "Am Nuthefließ 2", None),
        ("12073", "Landkreis Uckermark", "Stettiner Str. 21", "sozialamt@uckermark.de"),
    ]:
        ags = db.execute("SELECT min(ags) FROM gemeinde WHERE kreis_ags=?", (district,)).fetchone()[0]
        result = ask(binary, path, f"/resolve/competence?place_id=place:ags:{ags}&kind=asylblg_grund")
        card = result.get("resolved") or {}
        if (result.get("status") != "ok" or label not in card.get("name", "")
                or card.get("street") != address or card.get("email") != mail):
            yield f"{ags} should use the current department {label} at {address}"
            continue
        proof = result["assignments"][0]["evidence"][0]
        if (proof.get("territory_review") or {}).get("area") != ags:
            yield f"{ags} should include the territorial evidence"
        if district in ("12060", "12061", "12063", "12064", "12067", "12068", "12072"):
            contact = card.get("contact_source") or {}
            if not contact.get("sha256") or not contact.get("url"):
                yield f"{ags} should identify the source of the revised address"
        if district in ("12063", "12064") and any(card.get(f) is not None for f in ("lat", "lon")):
            yield f"{ags} has stale coordinates after a change of street"
    # Kusel publishes Referat 40 for housing within Abteilung 4. Only the
    # redundant housing listing changes. Keep the parent for its social work.
    for oe, kind, expected in [("L100039.OE.200668000", "sozialamt", 87),
                               ("L100039.OE.200668000", "wohngeldstelle", 0),
                               ("L100039.OE.254780655", "wohngeldstelle", 98),
                               ("L100039.OE.208113371", "sgb12_kap4", 67),
                               ("L100041.OE.110370902", "sozialamt", 37)]:
        count = db.execute("""
            SELECT count(*) FROM competence c JOIN authority_external_id x USING(authority_id)
            WHERE x.scheme='pvog_oe' AND x.value=? AND c.kind=? AND c.rank=0 AND c.level='gemeinde'
        """, (oe, kind)).fetchone()[0]
        if count != expected:
            yield f"{oe} has unexpected duties for {kind}, expected {expected}, got {count}"


def coverage(db):
    # Rank 1 and a general office for a different benefit cannot close a gap.
    # Use the same four geographic scopes as the resolver.
    for kind in ("sozialamt", "sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich",
                 "asylblg_behoerde", "asylblg_grund", "asylblg_analog", "auslaenderbehoerde",
                 "buergeramt", "standesamt", "wohngeldstelle", "jugendamt", "sgb2_traeger", "jobcenter"):
        missing = db.execute(EMPTY, (kind,)).fetchall()
        if missing:
            yield f"{kind} has no primary office for {len(missing)} municipalities including {missing[:3]}"


def rotenburg_services(db, binary, path):
    # The district lists several locations, with a different visit for Wohngeld.
    # A service desk is neither a sole branch nor the general office's address.
    general = {3247: "Amtsallee 7", 3249: "Hopfengarten 2", 3250: "Bremer Str. 19"}
    for i, street in general.items():
        record = ask(binary, path, f"/authorities/{i}")
        if (record.get("street") != street or record.get("email") != "sozialamt@lk-row.de"
                or record.get("service_contact") or record.get("contact_source")):
            yield f"{i} should retain its original general contact without service provenance"
    for kind, mailbox, locations in (
            ("wohngeldstelle", "wohngeld", {3247: "Amtsallee 7", 3249: "Schäfergarten 1"}),
            ("asylblg_behoerde", "asylleistungen", general),
            ("asylblg_grund", "asylleistungen", general),
            ("asylblg_analog", "asylleistungen", general),
            ("sgb12_kap3_ortlich", "grundsicherung", {3247: "Amtsallee 7"}),
            ("sgb12_kap4", "grundsicherung", {3247: "Amtsallee 7"})):
        actual = dict(db.execute("""
            SELECT c.authority_id,count(DISTINCT c.area) FROM competence c
            JOIN office_contact_source o ON o.authority_id=c.authority_id
            JOIN json_each(o.service_contacts) j ON j.key=c.kind
            WHERE c.area LIKE '03357%' AND c.kind=? AND c.rank=0
              AND json_extract(j.value,'$.kind')=c.kind AND o.fields='[]'
            GROUP BY c.authority_id""", (kind,)))
        if actual != {i: 57 for i in locations}:
            yield f"Rotenburg {kind} service coverage across 57 towns: {actual}"
        for code in ("03357001", "03357057"):
            r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind={kind}")
            cards = [r["resolved"]] if r.get("resolved") else r.get("candidates", [])
            if set(locations) != {x["id"] for x in cards}:
                yield f"{code} {kind} must retain the complete original office set"
            for c in cards:
                desk = c.get("service_contact") or {}
                source = desk.get("source") or {}
                if (desk.get("kind") != kind or desk.get("email", "").lower() != mailbox+"@lk-row.de"
                        or (desk.get("visiting_address") or {}).get("street") != locations.get(c["id"])
                        or c.get("street") != general.get(c["id"]) or c.get("email") != "sozialamt@lk-row.de"
                        or not source.get("url", "").startswith("https://www.lk-row.de/")
                        or len(source.get("sha256", "")) != 64 or not desk.get("scope")):
                    yield f"{code} {kind} #{c['id']} needs a scoped contact and a separate source"
                if mailbox == "wohngeld" and desk.get("phone") != "04261 983-4595":
                    yield f"{code} should show the Wohngeld information number"
                if mailbox == "grundsicherung" and "Hopfengarten 2" not in desk.get("scope", ""):
                    yield f"{code} {kind} should also mention the other published office"
    for kind in ("sozialamt", "sgb12_kap5_9_ortlich"):
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:03357001&kind={kind}")
        if any((r.get("resolved") or {}).get(field) for field in ("service_contact", "contact_source")):
            yield f"Rotenburg service-specific address appeared on unrelated {kind}"


def lower_saxony(db, binary, path):
    yield from rotenburg_services(db, binary, path)
    # The Region Hannover supervises and handles objections. Municipal
    # administrations carry out the ordinary decisions on its behalf.
    for kind in ("sozialamt", "sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"):
        counts = db.execute("""
            SELECT count(*), count(DISTINCT c.area), sum(b.body_key = c.area)
            FROM competence c JOIN authority a ON a.id=c.authority_id
            LEFT JOIN authority_body b ON b.authority_id=a.id
            WHERE c.kind=? AND c.level='gemeinde' AND c.rank=0
              AND c.area LIKE '03241%' AND a.valid_to IS NULL
        """, (kind,)).fetchone()
        if tuple(counts) != (21, 21, 21):
            yield f"{kind} in Region Hannover should start at all 21 municipal offices: {tuple(counts)}"
    for code, street in [("03241002", "Deisterplatz 2"), ("03241008", "Bothfelder Straße 33"),
                         ("03241011", "Goethestraße 2"), ("03241012", "An der Stadtmauer 1")]:
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind=sgb12_kap4")
        card = r.get("resolved") or {}
        if card.get("street") != street or (card.get("body") or {}).get("key") != code:
            yield f"{code} should show the local Sozialamt at {street} rather than the regional supervisor"
    for kind in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog"):
        counts = db.execute("""
            SELECT count(*), count(DISTINCT c.area), sum(a.name='Landkreis Stade - Soziales und Teilhabe')
            FROM competence c JOIN authority a ON a.id=c.authority_id
            WHERE c.kind=? AND c.level='gemeinde' AND c.rank=0
              AND c.area LIKE '03359%' AND a.valid_to IS NULL
        """, (kind,)).fetchone()
        if tuple(counts) != (36, 36, 36):
            yield f"{kind} in Stade should separate benefit administration from migration: {tuple(counts)}"
        hannover = db.execute("""
            SELECT count(*), count(DISTINCT c.area), sum(b.body_key = c.area),
                   sum(c.area='03241001' AND a.name='Stadt Hannover - 50 - Fachbereich Soziales')
            FROM competence c JOIN authority a ON a.id=c.authority_id
            LEFT JOIN authority_body b ON b.authority_id=a.id
            WHERE c.kind=? AND c.level='gemeinde' AND c.rank=0
              AND c.area LIKE '03241%' AND a.valid_to IS NULL
        """, (kind,)).fetchone()
        if tuple(hannover) != (21, 21, 21, 1):
            yield f"{kind} in Region Hannover should distinguish the 20 delegates and the capital: {tuple(hannover)}"
    # Team 3.1 now serves the district from both buildings. The linked
    # November 2026 list replaced older town-by-town contact lists.
    expected = {"sozialamt": "Landkreis Schaumburg - Sozialamt",
                "sgb12_kap3_ortlich": "Landkreis Schaumburg - Sozialamt - Team 3.1",
                "sgb12_kap4": "Landkreis Schaumburg - Sozialamt - Team 3.1",
                "sgb12_kap5_9_ortlich": "Landkreis Schaumburg - Sozialamt",
                "asylblg_behoerde": "Landkreis Schaumburg - Sozialamt - AsylbLG",
                "asylblg_grund": "Landkreis Schaumburg - Sozialamt - AsylbLG",
                "asylblg_analog": "Landkreis Schaumburg - Sozialamt - AsylbLG"}
    for kind, name in expected.items():
        rows = db.execute("""
            SELECT a.name,count(*),count(DISTINCT area) FROM competence c
            JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
            WHERE c.rank=0 AND c.level='gemeinde' AND c.kind=? AND c.area LIKE '03257%' GROUP BY a.name
        """, (kind,)).fetchall()
        if [tuple(r) for r in rows] != [(name, 38, 38)]:
            yield f"{kind} in Schaumburg should use {name} for 38 municipalities"
    for code in ("03257001", "03257003", "03257031", "03257035"):
        answer = ask(binary, path, f"/resolve/authority?kind=sgb12_kap4&ags={code}")
        card = answer.get("resolved") or {}
        if (card.get("postal_address") != "Jahnstraße 20, 31655 Stadthagen"
                or card.get("email") != "grundsicherung@schaumburg.de" or card.get("phone") != "05721 703-4447"
                or {(s["street"], s["city"]) for s in card.get("service_locations", [])}
                != {("Klosterstraße 20", "Rinteln"), ("Breslauer Straße 2-4", "Stadthagen")}):
            yield f"{code} should show both service points and the separate postal address"
    for code in ("03355001", "03355022", "03355003"):
        result = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind=wohngeldstelle")
        card = result.get("resolved") or {}
        oe = "L100040.OE.529420197" if code == "03355022" else "L100040.OE.618857858"
        intake = {a["external_ids"]["pvog_oe"] for a in result.get("filing_offices", [])}
        expected = {"L100040.OE.8739931", "L100040.OE.11094014"} if code == "03355001" else set()
        if ((card.get("external_ids") or {}).get("pvog_oe") != oe or intake != expected
                or (code != "03355022" and card.get("street") != "Auf dem Michaeliskloster 4")):
            yield f"{code} Wohngeld decision and intake offices are not separated"
        if code == "03355001":
            reviews = [p for a in result.get("assignments", []) for p in a.get("evidence", [])
                       if p.get("kind") == "curated_source_review" and "reviewed_on" in p]
            if len(reviews) != 3 or any(p["reviewed_on"] != "2026-12-23" for p in reviews):
                yield "Adendorf should identify the dated Wohngeld role review for all three entries"


def north_rhine_westphalia(db, binary, path):
    for kind in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog"):
        wrong = db.execute("""
            SELECT DISTINCT c.area FROM competence c
            JOIN authority a ON a.id=c.authority_id
            LEFT JOIN authority_body b ON b.authority_id=a.id
            WHERE c.kind=? AND c.level='gemeinde' AND c.rank=0 AND a.valid_to IS NULL
              AND substr(c.area,1,5) IN ('05166','05366','05554','05762','05770','05974')
              AND coalesce(b.body_key,'')<>c.area ORDER BY 1
        """, (kind,)).fetchall()
        if wrong:
            yield f"{kind} in NRW: {len(wrong)} municipal benefit offices still misassigned, including {wrong[0][0]}"
    for code, street, mail in [
        ("05770008", "Wilhelm-Kern-Platz 1", "soziales@espelkamp.de"),
        ("05770044", "Amtshausplatz 1", "soziales@stemwede.de"),
        ("05166032", "Königsallee 30", "fluechtlinge@viersen.de"),
        ("05974028", "Geiststraße 47", None),
    ]:
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind=asylblg_grund")
        card = r.get("resolved") or {}
        if (card.get("street") != street or (card.get("body") or {}).get("key") != code
                or mail and (card.get("email") or "").lower() != mail):
            yield f"{code} should show the published local contact for AsylbLG at {street}"
    for code in ("05762004", "05166008"):
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind=asylblg_grund")
        card = r.get("resolved") or {}
        proof = (r.get("assignments") or [{}])[0].get("evidence", [{}])[0]
        if (card.get("resolution_level") != "administration"
                or card.get("email") and card.get("email_scope") != "administration"
                or (proof.get("territory_review") or {}).get("resolution_level") != "administration"
                or "department_or_filing_address" not in proof.get("does_not_establish", [])):
            yield f"{code} should label the general municipal address and scope"


def municipal_housing(db, binary, path):
    # Landkreis budgets distinguish Fachaufsicht from local case handling.
    # The authority numbers for supervisory bodies are still valid for other tasks.
    for district, expected in [("03456", 25), ("03459", 34)]:
        rows = list(db.execute("""
            SELECT g.ags, substr(g.ars,1,9), c.authority_id, b.body_key
            FROM gemeinde g LEFT JOIN competence c ON c.area=g.ags
              AND c.kind='wohngeldstelle' AND c.rank=0 AND c.level='gemeinde'
            LEFT JOIN authority_body b ON b.authority_id=c.authority_id
            WHERE g.kreis_ags=? ORDER BY 1
        """, (district,)))
        if len(rows) != expected or len({r[0] for r in rows}) != expected:
            yield f"{district} expected one local housing authority in each of {expected} towns"
        for code, association, office, body in rows:
            if body not in (code, association):
                yield f"{code} unexpected Wohngeld office {office} with body {body}"
    for ags, street in [
        ("03456006", "Itterbecker Straße 11"), ("03456015", "Büchereiplatz"),
        ("03456003", "Föhnstraße 4"), ("03459003", "Lindenstraße 48"),
        ("03459006", "Frankfurter Straße 3"), ("03459008", "Marktring 13"),
        ("03459022", "Osnabrücker Straße 1"), ("03459026", "Alte Poststraße 5-7"),
    ]:
        r = ask(binary, path, f"/resolve/authority?kind=wohngeldstelle&ags={ags}")
        a = r.get("resolved") or {}
        if a.get("street") != street or r.get("filing_offices"):
            yield f"{ags} expected district-confirmed local service at {street}"
        if ags == "03459008" and a.get("resolution_level") != "administration":
            yield "Belm only confirms the general municipal address"
    # Do not transfer a different visiting address to other duties at Markt 2.
    if db.execute("SELECT street FROM authority WHERE id=20230").fetchone()[0] != "Markt 2":
        yield "Schüttorf housing site replaced the general address"


def housing_boundaries(db, binary, path):
    # Service locations can differ from the main address of the Sozialamt.
    # Exercise every desk in the district, including the three dual listings.
    north = {"12061020", "12061112", "12061260", "12061332",
             "12061433", "12061444", "12061540", "12061572"}
    codes = {r[0] for r in db.execute("SELECT ags FROM gemeinde WHERE kreis_ags='12061'")}
    if len(codes) != 37 or not north.issubset(codes):
        yield "Dahme-Spreewald territory changed"
    for code in sorted(codes):
        r = ask(binary, path, f"/resolve/authority?kind=wohngeldstelle&ags={code}")
        card = r.get("resolved") or {}
        service = card.get("service_contact") or {}
        site = service.get("visiting_address") or {}
        expected = (("Brückenstraße 41", "15711", "Königs Wusterhausen") if code in north
                    else ("Beethovenweg 14", "15907", "Lübben (Spreewald)"))
        if (card.get("id") != 9547 or service.get("email") != "wohngeld@dahme-spreewald.de"
                or tuple(site.get(k) for k in ("street", "plz", "city")) != expected):
            yield f"{code} expected a dedicated Wohngeld desk in {expected[2]}"
    general = ask(binary, path, "/resolve/authority?kind=sozialamt&ags=12061020")["resolved"]
    if general.get("service_contact") or general.get("street") != "Beethovenweg 14":
        yield "The housing desk must not change the Sozialamt address"
    for code, decision, intake in [
        ("06413000", 20750, None), ("07313000", 20866, None), ("06435025", 20777, 20784),
        ("12061020", 9547, 10699), ("12061444", 9547, 11672), ("12061540", 9547, 11673),
        ("12070296", 21034, 7556), ("12069596", 21033, 7591), ("12069632", 21033, 7589),
    ]:
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind=wohngeldstelle")
        offices = r.get("filing_offices", [])
        if ((r.get("resolved") or {}).get("id") != decision
                or [o["id"] for o in offices] != ([intake] if intake else [])):
            yield f"{code} expected Wohngeld decision {decision} and intake {intake}"
            continue
        if intake and not all(any(e.get("reviewed_on") == "2026-12-23"
                                  and "deciding_body" in e.get("supports", [])
                                  for e in a["evidence"]) for a in r["assignments"]):
            yield f"{code} missing date or deciding authority evidence"
        if code == "12070296" and offices[0].get("street") != "Großer Markt 1 a":
            yield "The municipal address in Perleberg is truncated"
        if decision == 21033 and {s["street"] for s in r["resolved"].get("service_locations", [])} != {
                "Lankeweg 4", "Papendorfer Weg 1"}:
            yield f"{code} missing one of the two district visitor locations"
    if not db.execute("SELECT 1 FROM competence WHERE rank=0 AND kind='sozialamt' "
                      "AND area='07313000' AND authority_id=7754").fetchone():
        yield "Landau's Sozialamt must retain its other tasks"


def housing_roles(db, binary, path):
    for code, number, expected in [
        ("07336", 7823, 98), ("07135", 20851, 89), ("06534", 20815, 21),
        ("09176", 8720, 31), ("10045", 21006, 7), ("16070", 21208, 15),
        ("03351", 20180, 21), ("03158", 2810, 31),
    ]:
        n = db.execute("""
            SELECT count(DISTINCT area) FROM competence WHERE authority_id=? AND rank=0
              AND kind='wohngeldstelle' AND level='gemeinde' AND substr(area,1,5)=?
        """, (number, code)).fetchone()[0]
        if n != expected:
            yield f"{code} expected {expected} housing assignments for {number}, found {n}"
    for number in (7821, 7608, 20814, 8721, 21005, 21209, 3106, 20138, 20078, 2488):
        if db.execute("SELECT 1 FROM competence WHERE authority_id=? AND rank=0 AND kind='wohngeldstelle'",
                      (number,)).fetchone():
            yield f"General or duplicate office {number} still listed as a second housing service"
    for code, number, intake in [
        ("03158002", 2810, 20139), ("06534011", 20815, 5629), ("06534003", 20815, 20816),
        ("06534015", 20815, 5632), ("06534018", 20815, 5651), ("06534021", 20815, 5655),
        ("06534014", 20817, None), ("16070029", 21210, None), ("08415050", 20971, None),
        ("08415061", 20972, None), ("01054002", 2324, None), ("01058031", 2489, None),
    ]:
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind=wohngeldstelle")
        decider = (r.get("resolved") or {}).get("id")
        received = [o["id"] for o in r.get("filing_offices", [])]
        if decider != number or received != ([intake] if intake else []):
            yield f"Incorrect housing decision or intake for {code}, expected {number}/{intake}"
    for code, mail in [
        ("07313000", "wohngeld@landau.de"),
        ("07135001", "wohngeldbehoerde@cochem-zell.de"),
        ("09176123", "wohngeld@lra-ei.bayern.de"),
        ("03351001", "wohngeld@lkcelle.de"),
    ]:
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind=wohngeldstelle")
        card = r.get("resolved") or {}
        service = card.get("service_contact") or {}
        if ((service.get("email") or "").lower() != mail or service.get("kind") != "wohngeldstelle"
                or not (service.get("source") or {}).get("sha256")):
            yield f"No verified service-specific housing mailbox for {code}"
        if card:
            whole = ask(binary, path, f"/authorities/{card['id']}")
            if whole.get("service_contact") or (whole.get("email") or "").lower() == mail:
                yield f"Housing mailbox was promoted to a general-purpose mailbox for {code}"
    il = ask(binary, path, "/resolve/authority?ags=16070001&kind=wohngeldstelle").get("resolved") or {}
    if il.get("street") != "Dr.-Bonnet-Weg 1" or "Ritterstr." not in (il.get("postal_address") or ""):
        yield "Ilm-Kreis must give separate visiting and postal addresses for housing allowance"
    rt = ask(binary, path, "/resolve/authority?ags=08415014&kind=wohngeldstelle")
    card = rt.get("resolved") or {}
    if (card.get("email") != "wohngeld@kreis-reutlingen.de"
            or {s["street"] for s in card.get("service_locations", [])}
            != {"Karlstraße 99", "Bismarckstraße 7"}):
        yield "The two Reutlingen service points should remain visible together with the service mailbox"


def postal_contacts(db, binary, path):
    rows = db.execute("""
        SELECT a.id FROM authority a WHERE a.valid_to IS NULL
         AND a.id IN (SELECT authority_id FROM competence WHERE rank=0)
         AND (a.street LIKE 'Postfach %' OR a.street LIKE 'PF %')
    """).fetchall()
    if rows:
        yield f"{len(rows)} offices still have a mailbox instead of a street"
    for i, box in ((2212, "7007"), (7345, "1455"), (12212, "1144"), (9745, "11 29"),
                   (23546, "1365"), (23710, "10 03 08"), (21146, "30 01 52"), (7274, "3153")):
        card = ask(binary, path, f"/authorities/{i}")
        if f"Postfach {box}" not in (card.get("postal_address") or ""):
            yield f"{i} should preserve the recorded mailbox"
    for i in (7181, 23702):
        body = ask(binary, path, f"/authorities/{i}").get("body") or {}
        admin = body.get("administration") or {}
        if admin.get("street") or not (admin.get("postal_address") or "").startswith("Postfach "):
            yield f"{i} general address must keep the administration's PO box separate from its street"
    # Postal placeholder localities must not override a physical address.
    for i, street, plz in [(7345, "August-Bebel-Straße 3", "18209"),
                           (22715, "August-Bebel-Straße 3", "18209"),
                           (23702, "August-Bebel-Straße 3", "18209"),
                           (23703, "Am Wall 3-5", "18273")]:
        r = ask(binary, path, f"/authorities/{i}")
        if (r.get("street") != street or r.get("plz") != plz
                or "18264" not in (r.get("postal_address") or "")):
            yield f"{i} should preserve separate postal and visiting codes in Landkreis Rostock"


def department_contacts(db, binary, path):
    returning = db.execute("""SELECT fetched_at,source_updated_at,email FROM authority
        WHERE id=8251 AND valid_to IS NULL""").fetchone()
    if (not returning or returning[0] != "2026-12-23" or not (returning[1] or "").startswith("2026-12-23")
            or returning[2] != "migrationsamt@enzkreis.de"):
        yield "Enzkreis must refresh a returning unit from its observed detail in the relations archive"
    for kind, office in (("sozialamt", 22715), ("sgb12_kap3_ortlich", 22715),
                         ("sgb12_kap4", 22715), ("sgb12_kap5_9_ortlich", 7345)):
        rows = list(db.execute("""SELECT area,authority_id FROM competence
            WHERE kind=? AND rank=0 AND level='gemeinde' AND area LIKE '13072%'""", (kind,)))
        if len(rows) != 112 or len({area for area, i in rows if i == office}) != 112:
            yield f"Landkreis Rostock must distinguish Grundsicherung and Pflege in all 112 towns for {kind}"
    ids = list(db.execute("""SELECT c.area,c.authority_id FROM competence c
        JOIN gemeinde g ON c.area=g.ags WHERE g.ars LIKE '072355008%' AND c.kind='standesamt' AND c.rank=0"""))
    if len(ids) != 29 or len({area for area, i in ids if i == 23546}) != 29:
        yield "All 29 towns in Saarburg-Kell need the registry office rather than the parent department"
    for i, street, plz, box in ((22192, "Schlossberg 6", "54439", "1365"),
                                 (9745, "Marktplatz 1", "73061", "11 29"),
                                 (12212, "Hausener Straße 1", "72505", "1144"),
                                 (23710, "Postplatz 5", "08523", "10 03 08"),
                                 (9879, "Ernst-Frey-Straße 10", "76135", "76124")):
        card = ask(binary, path, f"/authorities/{i}")
        if (card.get("street") != street or card.get("plz") != plz
                or box not in (card.get("postal_address") or "")
                or not (card.get("contact_source") or {}).get("sha256")):
            yield f"{i} should have both a verified visiting address and the original postal destination"
        if i == 23710 and card.get("email") != "sozialerdienstjugendamt@vogtlandkreis.de":
            yield "Vogtlandkreis must use the Sozialer Dienst mailbox"
    for place, kind, street, email in (
            ("08117018", "standesamt", "Marktplatz 1", "Standesamt@stadt.ebersbach.de"),
            ("08117018", "gewerbeamt", "Marktplatz 1", "gewerbe@stadt.ebersbach.de"),
            ("08437065", "standesamt", "Hausener Straße 1", None)):
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{place}&kind={kind}")
        a = r.get("resolved") or {}
        if (kind not in a.get("name", "").lower() or a.get("street") != street
                or (email and a.get("email") != email)):
            yield f"{place} must route {kind} to its own department"
    for kind in ("sozialamt", "sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"):
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:08212000&kind={kind}")
        a = r.get("resolved") or {}
        service = a.get("service_contact") or {}
        if (a.get("id") != 9879 or a.get("email") != "infotheke@sjb.karlsruhe.de"
                or service.get("email") != "vermittlungsstelle@sjb.karlsruhe.de"
                or "Erstberatung" not in service.get("scope", "") or service.get("kind") != kind):
            yield f"Karlsruhe {kind} needs the first consultation contact separately from the main desk"
    for kind in ("jobcenter", "sgb2_traeger"):
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:01002000&kind={kind}")
        a = r.get("resolved") or {}
        sites = a.get("service_locations") or []
        if (a.get("id") != 2212 or a.get("street") or a.get("plz") != "24170" or len(sites) != 7
                or len({site["street"] for site in sites}) != 7 or "Straßenverzeichnis" not in str(r.get("caveats"))
                or not any("unter 25" in site["name"] and site["street"] == "Gaardener Ring 3" for site in sites)):
            yield f"Kiel {kind} requires seven sites, age and street guidance, and a single central mailbox"


def city_service_locations(db, binary, path):
    hh = ask(binary, path, "/resolve/competence?place_id=place:ags:02000000&kind=buergeramt")
    card = hh.get("resolved") or {}
    sites = card.get("service_locations", [])
    addresses = {(site["street"], site["plz"]) for site in sites}
    if (card.get("id") != 6074 or "Hamburg Service" not in card.get("name", "")
            or card.get("street") or card.get("plz") or card.get("phone") != "115"
            or len(sites) != 21 or len(addresses) != 21
            or ("Curslacker Deich 175", "21039") not in addresses
            or ("Großer Burstah 6", "20457") not in addresses
            or any("Poppenhusen" in s["street"] for s in sites)
            or sum(bool(s.get("mobile")) for s in sites) != 8
            or "Statistik" not in (card.get("contact_source") or {}).get("original_name", "")
            or "Barmbek-Uhlenhorst" not in str(hh.get("caveats"))):
        yield "Hamburg needs the public network including mobile offices, except the closed branch"
    berlin = "/resolve/competence?place_id=place:ags:11000000&kind="
    for kind in ("asylblg_aufnahme", "asylblg_grund", "asylblg_analog"):
        reception = kind == "asylblg_aufnahme"
        r = ask(binary, path, berlin + kind + ("" if reception else "&status=asylum_seeker"))
        a = r.get("resolved") or {}
        service = a.get("service_contact") or {}
        site = service.get("visiting_address") or {}
        expected = ("Oranienburger Straße 285", "13437") if reception else ("Goslarer Ufer 15", "10589")
        if (a.get("id") != 19963 or "10721 Berlin" not in (a.get("postal_address") or "")
                or a.get("email") != "Poststelle@LAF.Berlin.de" or service.get("kind") != kind
                or not (service.get("source") or {}).get("sha256")
                or (site.get("street"), site.get("plz")) != expected):
            yield f"{kind} in Berlin must separate the LFU postal and visiting addresses"
        if reception:
            if service.get("email") or not all(t in service.get("scope", "") for t in ("Haus 2", "Haus 22", "Tegel")):
                yield "Berlin reception must distinguish the first stop from the registration appointment"
        elif service.get("email") != "Leistungen@LAF.Berlin.de":
            yield f"Berlin {kind} should use the Leistungsbereich mailbox"
    generic = ask(binary, path, "/authorities/19963")
    whole = generic.get("authority", generic)
    if whole.get("service_contact") or "Leistungen@LAF" in str(whole) or whole.get("street"):
        yield "Do not attach a single reception desk or benefits mailbox to all LFU tasks"
    missing = ask(binary, path, berlin + "asylblg_grund")
    if missing.get("resolved") or len(missing.get("candidates", [])) != 13:
        yield "The Berlin contact correction must preserve the open status and district question"
    empty = list(db.execute("""SELECT a.id FROM authority a
        LEFT JOIN office_contact_source o ON o.authority_id=a.id
        WHERE a.valid_to IS NULL AND a.street IS NULL AND a.postal_address IS NULL
          AND coalesce(json_array_length(o.service_locations),0)=0
          AND EXISTS (SELECT 1 FROM competence c WHERE c.rank=0 AND c.authority_id=a.id)"""))
    if empty:
        yield f"{len(empty)} active primary offices lack a street, mailing address and service location"


def local_address_reviews(db, binary, path):
    examples = [
        (2935, "Zum Niederntor 26", "31832", "Springe", 0),
        (3059, "Schloßplatz 2", "27318", "Hoya/Weser", 2),
        (3067, "Am Markt 4", "31592", "Stolzenau", 0),
        (3156, "Westerbüttel 13", "27639", "Wurster Nordseeküste", 2),
        (3158, "Hauptstraße 15", "21279", "Hollenstedt", 0),
        (3165, "Hauptstraße 14", "21279", "Hollenstedt", 0),
        (3663, "Burgstraße 6", "27793", "Wildeshausen", 0),
        (3664, "Am Markt 1", "27793", "Wildeshausen", 0),
        (3697, "Alte Poststraße 5-7", "49586", "Neuenkirchen", 3),
        (22066, "Ortstraße 28", "31618", "Liebenau", 0),
        (2522, "Reeperbahn 2", "24376", "Kappeln", 0),
        (3996, "Albert-Oetker-Straße 98", "47877", "Willich", 0),
        (8464, "Rathausplatz 1", "79576", "Weil am Rhein", 0),
        (11908, "Karlsruher Str. 2", "76359", "Marxzell", 0),
        (25248, "Markt 1-3", "04821", "Brandis", 0),
    ]
    for key, street, plz, city, count in examples:
        detail = ask(binary, path, f"/authorities/{key}")
        a = detail.get("authority", detail)
        if ((a.get("street"), a.get("plz"), a.get("city")) != (street, plz, city)
                or not (a.get("contact_source") or {}).get("sha256")
                or len(a.get("service_locations", [])) != count):
            yield f"{key} should use the department's service location(s), including {street}, {plz} {city}"
    city = ask(binary, path, "/resolve/competence?place_id=place:ags:05166036&kind=jugendamt")
    if (city.get("resolved") or {}).get("street") != "Brauereistraße 7":
        yield "Use Willich's full Jugendamt instead of a single ASD district"
    wg = ask(binary, path, "/resolve/competence?place_id=place:ags:05554016&kind=wohngeldstelle")
    if (wg.get("resolved") or {}).get("street") != "Marktplatz 1":
        yield "Gescher publishes one municipal housing office at Marktplatz 1"
    dh = ask(binary, path, "/resolve/competence?place_id=place:ags:03251012&kind=wohngeldstelle")
    if ((dh.get("resolved") or {}).get("service_contact") or {}).get("email") != "wohngeld@stadt-diepholz.de":
        yield "Diepholz's housing mailbox should be scoped to Wohngeld"

    # A catch-all counselling unit, one team's remit or a literal placeholder
    # must not silently become the general child welfare authority.
    expected = {
        "09184129": ("09184", "Mariahilfplatz 17", "81541"),
        "09190117": ("09190", "Pütrichstraße 10", "82362"),
        "09676117": ("09676", "Römerstraße 18-24", "63785"),
        "09772147": ("09772", "Prinzregentenplatz 4", "86150"),
        "09772184": ("09772", "Prinzregentenplatz 4", "86150"),
        "09777130": ("09777", "Schwabenstr. 11", "87616"),
        "05978004": ("05978004", "Rathausplatz 1", "59192"),
        "05978024": ("05978024", "Willy-Brandt-Platz 1", "44532"),
        "05978028": ("05978028", "Am Stadtpark 1", "58239"),
        "05978036": ("05978036", "Rathausplatz 1", "59423"),
        "05978040": ("05978040", "Bahnhofstr. 8", "59368"),
    }
    for suffix in ("008", "012", "016"):
        expected["05978" + suffix] = ("05978", "Viktoriastraße 4", "59425")
    for district, street, plz, n in [
            ("15082", "Am Flugplatz 1", "06366", 10),
            ("03155", "Medenheimer Str. 6/8", "37154", 11)]:
        places = list(db.execute("""SELECT ags FROM gemeinde WHERE kreis_ags=?
            AND coalesce(kind,'') NOT LIKE '%(unbewohnt)%'""", (district,)))
        if len(places) != n:
            yield f"unexpected municipality count in {district}"
        for (area,) in places:
            expected[area] = (district, street, plz)
            if district == "03155":
                for kind, location in [("sgb12_kap3_ortlich", "Wallstr. 40"),
                        ("sgb12_kap4", "Wallstr. 40"), ("sgb12_kap5_9_ortlich", street)]:
                    value = ask(binary, path, f"/resolve/competence?place_id=place:ags:{area}&kind={kind}")
                    a = value.get("resolved") or {}
                    if a.get("street") != location or (a.get("body") or {}).get("key") != district:
                        yield f"{kind} in {area} must distinguish FB 35 from other services in Northeim"
    for ags, wanted in expected.items():
        result = ask(binary, path, f"/resolve/competence?place_id=place:ags:{ags}&kind=jugendamt")
        card = result.get("resolved") or {}
        if (((card.get("body") or {}).get("key"), card.get("street"), card.get("plz")) != wanted
                or not (card.get("contact_source") or {}).get("sha256")):
            yield f"{ags} needs its published Jugendamt and location"
        if ags == "09190117" and {site["plz"] for site in card.get("service_locations", [])} != {"82362","86956"}:
            yield "The two offices of the Jugendamt Weilheim-Schongau must remain separate"
    for ags in ("05978004", "05978008", "05978016", "05978028", "05978040"):
        for kind in ("sozialamt", "sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"):
            result = ask(binary, path, f"/resolve/competence?place_id=place:ags:{ags}&kind={kind}")
            card = result.get("resolved") or {}
            if ((card.get("body") or {}).get("key") != ags or not card.get("street")
                    or "Hilfe zur Pflege" not in json.dumps(result, ensure_ascii=False)):
                yield f"{ags} {kind} needs the municipality with Kreis Unna's distinct care remit"


def delegation_checks(db, binary, path, district, count, cases, phrases):
    """Local decisions on ordinary benefits do not transfer the entire SGB XII."""
    for kind in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog", "sozialamt",
                 "sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich"):
        outline = db.execute("""
            SELECT g.ags, count(c.authority_id),
                   sum(b.body_key = CASE WHEN ?='sgb12_kap5_9_ortlich' THEN g.kreis_ags
                       WHEN substr(g.ars,6,1)='5' THEN substr(g.ars,1,9) ELSE g.ags END)
            FROM gemeinde g LEFT JOIN competence c ON c.area=g.ags
                 AND c.level='gemeinde' AND c.rank=0 AND c.kind=?
            LEFT JOIN authority_body b ON b.authority_id=c.authority_id
            WHERE g.kreis_ags=? GROUP BY g.ags
        """, (kind, kind, district)).fetchall()
        bad = [ags for ags, n, correct in outline if n != 1 or correct != 1]
        if len(outline) != count or bad:
            yield f"{kind} in {district} has {len(bad)} wrong or ambiguous results for {len(outline)}/{count} towns"
    for code in cases:
        for kind, words in phrases.items():
            r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind={kind}")
            assignment = (r.get("assignments") or [{}])[0]
            review = (assignment.get("evidence") or [{}])[0].get("territory_review") or {}
            sources = [review.get("source") or {}, *review.get("supporting_sources", [])]
            facts = assignment.get("unresolved_facts", [])
            if (r.get("status") != "ok" or any(word not in review.get("scope", "") for word in words)
                    or not any("#page=" in s.get("url", "") and s.get("sha256") for s in sources)
                    or not any(f["code"] == "delegated_benefit_scope" for f in facts)):
                yield f"{code} {kind} should show the ordinance and its specific exceptions"
            if district == "07233" and kind.startswith("asylblg"):
                contact = review.get("exception_contact") or {}
                if (contact.get("street") != "Mainzer Straße 25" or "vertraglich" not in contact.get("scope", "")
                        or not (contact.get("source") or {}).get("sha256")):
                    yield f"{code} {kind} needs the separate district contact for contract accommodation"
        for kind, expected in (("asylblg_grund&facility=land_aufnahme", 19996),
                               ("sgb12_kap4&facility=stationaer", 20059)):
            r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind={kind}")
            if (r.get("resolved") or {}).get("id") != expected:
                yield f"{code} {kind} must keep the supra-local alternative"


def rheinland_pfalz_delegations(db, binary, path):
    yield from delegation_checks(db, binary, path, "07133", 118, (
        "07133006", "07133003", "07133001", "07133002", "07133008", "07133018"), {
        "sgb12_kap3_ortlich": ("eigenen Namen", "vollstationär", "Eingliederungshilfe", "U18"),
        "sgb12_kap4": ("eigenen Namen", "vollstationär", "Eingliederungshilfe", "U18"),
        "sgb12_kap5_9_ortlich": ("Kapitel V", "§ 70", "§ 74", "Pflege"),
        "asylblg_grund": ("Zuweisung", "Auszahlung", "Notunterkünften"),
        "asylblg_analog": ("Zuweisung", "Auszahlung", "Notunterkünften"),
    })
    for ags, street, email in (
            ("07133006", "Hochstr. 48", "sozialamt@bad-kreuznach.de"),
            ("07133003", "Rheingrafenstr. 11", None),
            ("07133001", "Bahnhofstraße 6", "sozialamt@vg-nahe-glan.de"),
            ("07133002", "Nahestraße 63", None),
            ("07133008", "Kirchstraße 3", None),
            ("07133018", "Naheweinstraße 84", None)):
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{ags}&kind=sgb12_kap4")
        a = r.get("resolved") or {}
        if a.get("street") != street or (email and a.get("email") != email):
            yield f"{ags} should use the social office, including a separate location from the town hall"
    yield from delegation_checks(db, binary, path, "07233", 109, ("07233006", "07233003", "07233002"), {
        "asylblg_grund&facility=kommunale_unterkunft": ("§ 3", "Gemeinschaftsunterkünften", "vertraglich"),
        "asylblg_analog": ("§ 2", "Gemeinschaftsunterkünften", "vertraglich"),
        "sgb12_kap3_ortlich": ("§ 27b", "§ 27c", "Schulverhältnis", "Pflegefamilie"),
        "sgb12_kap4": ("stationär", "SGB IX", "Pflegefamilie"),
        "sgb12_kap5_9_ortlich": ("Behandlungsscheine", "§ 74"),
    })
    yield from delegation_checks(db, binary, path, "07231", 107, (
        "07231134", "07231502", "07231008", "07231006", "07231001", "07231004"), {
        "asylblg_grund": ("§ 4", "§ 6", "§ 264", "Bildung und Teilhabe"),
        "asylblg_analog": ("§ 2", "vergleichbar", "§ 264", "SGB XII"),
        "sgb12_kap3_ortlich": ("§ 27c", "Hilfe-/Bedarfsgemeinschaft", "Eingliederungshilfe"),
        "sgb12_kap4": ("Einrichtungen", "Wohnformen", "drei Monaten"),
        "sgb12_kap5_9_ortlich": ("Fachbereich 30", "Fachbereich 31", "weiter"),
    })
    for kind in ("asylblg_grund", "sgb12_kap4"):
        result = ask(binary, path, f"/resolve/competence?place_id=place:ags:07231006&kind={kind}")
        card = result.get("resolved") or {}
        if (card.get("resolution_level") != "administration" or card.get("street") != "Saarstraße 7-9"
                or card.get("email_scope") != "administration"):
            yield f"Thalfang {kind} should only give the verified administration contact"
    for ags, label in (("07231134", "Sozialamt"), ("07231502", "Ordnungsabteilung"),
                       ("07231008", "Sozialbereich"), ("07231001", "Bürgerdienste"),
                       ("07231004", "Sozialamt")):
        for kind in ("asylblg_grund", "sgb12_kap4"):
            r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{ags}&kind={kind}")
            card = r.get("resolved") or {}
            if label not in card.get("name", "") or (ags == "07231008" and card.get("street") != "Gestade 18"):
                yield f"{ags} {kind} needs the responsible department and a clean street"


def north_social_offices(db, binary, path):
    for kind in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog"):
        outline = list(db.execute("""
            SELECT g.ags,count(c.authority_id),sum(b.body_key = CASE
                WHEN substr(g.ars,6,1)='5' THEN substr(g.ars,1,9) ELSE g.ags END)
            FROM gemeinde g LEFT JOIN competence c ON c.area=g.ags
                 AND c.level='gemeinde' AND c.rank=0 AND c.kind=?
            LEFT JOIN authority_body b ON b.authority_id=c.authority_id
            WHERE g.kreis_ags='01051' AND substr(g.ars,1,9) NOT IN ('010515163','010515166')
            GROUP BY g.ags
        """, (kind,)))
        bad = [ags for ags, n, correct in outline if n != 1 or correct != 1]
        if len(outline) != 89 or bad:
            yield f"{kind} in Dithmarschen has {len(bad)} wrong results for {len(outline)}/89 towns"
    for ags, street, email in (
            ("01051011", "Albert-Schweitzer-Straße 9", "asylundwohngeld@stadt-brunsbuettel.de"),
            ("01051044", "Postelweg 1", None),
            ("01051048", "Kirchspielsweg 6", "soziales@amt-heider-umland.de"),
            ("01051005", "Kirchspielsschreiber-Schmidt-Straße 1", None),
            ("01051013", "Kaiser-Wilhelm-Platz", "soziales@amt-bw.de"),
            ("01051001", "Roggenstraße 14", None)):
        base = f"/resolve/competence?place_id=place:ags:{ags}&kind=asylblg_grund"
        r = ask(binary, path, base)
        a = r.get("resolved") or {}
        review = ((r.get("assignments") or [{}])[0].get("evidence") or [{}])[0].get("territory_review") or {}
        if (a.get("street") != street or (email and a.get("email") != email)
                or "wohngeld@stadt-heide" in (a.get("email") or "")
                or not any("#page=426" in s["url"] for s in review.get("supporting_sources", []))
                or "Landesunterkunft" not in review.get("scope", "")):
            yield f"{ags} needs the local AsylbLG contact and a separate reception warning"
        if ags == "01051005" and {site["city"] for site in a.get("service_locations", [])} != {
                "Hennstedt", "Lunden", "Tellingstedt"}:
            yield "The Amt Eider needs all three AsylbLG sites"
        facility = ask(binary, path, base + "&facility=land_aufnahme")
        if (facility.get("resolved") or {}).get("id") != 20049:
            yield f"{ags} must preserve the state reception authority"
    remaining = db.execute("""SELECT count(DISTINCT area) FROM competence WHERE authority_id=2433
        AND area LIKE '01057%' AND kind='sgb12_kap5_9_ortlich' AND rank=0""").fetchone()[0]
    if remaining != 85:
        yield "Plön needs a separate district contact for nursing care, with exceptions for delegated benefits"
    for kind in ("sozialamt", "sgb12_kap3_ortlich", "sgb12_kap4"):
        outline = list(db.execute("""
            SELECT g.ags,count(c.authority_id),sum(b.body_key = CASE
                WHEN g.ags IN ('01057001','01057009') THEN '01057057'
                WHEN substr(g.ars,6,1)='5' THEN substr(g.ars,1,9) ELSE g.ags END)
            FROM gemeinde g LEFT JOIN competence c ON c.area=g.ags
                 AND c.level='gemeinde' AND c.rank=0 AND c.kind=?
            LEFT JOIN authority_body b ON b.authority_id=c.authority_id
            WHERE g.kreis_ags='01057' OR g.ags='01062061' GROUP BY g.ags
        """, (kind,)))
        bad = [ags for ags, n, correct in outline if n != 1 or correct != 1]
        if len(outline) != 86 or bad:
            yield f"{kind} in Kreis Plön and Reinfeld has {len(bad)} wrong results for {len(outline)}/86 towns"
    for code, extra in (("01057001", "Ascheberg"), ("01057009", "Bösdorf"),
                        ("01057016", "Schwentinental"), ("01057062", "Brennstoff"),
                        ("01057005", "Brennstoff"), ("01062061", "Geldleistungen")):
        for kind in ("sgb12_kap3_ortlich", "sgb12_kap4"):
            r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind={kind}")
            assignment = (r.get("assignments") or [{}])[0]
            review = (assignment.get("evidence") or [{}])[0].get("territory_review") or {}
            sources = [review.get("source") or {}, *review.get("supporting_sources", [])]
            expected = (extra, "im Namen des Kreises", "Einrichtungen")
            if code == "01062061":
                expected += ("§ 22", "Sachleistungen", "Widerspruch")
            if (r.get("status") != "ok" or any(word not in review.get("scope", "") for word in expected)
                    or not any("#page=" in s.get("url", "") and s.get("sha256") for s in sources)
                    or not any(f["code"] == "delegated_benefit_scope" for f in assignment.get("unresolved_facts", []))):
                yield f"{code} {kind} should show the limits of the delegated decision"
    for kind in ("sgb12_kap4", "asylblg_grund", "wohngeldstelle"):
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:01057062&kind={kind}")
        local_part = "wohngeld" if kind == "wohngeldstelle" else "soziales"
        if (r.get("resolved") or {}).get("email") != f"{local_part}@preetz.de":
            yield f"Preetz {kind} needs the correct team mailbox"
    for kind in ("sgb12_kap4", "buergeramt", "standesamt", "gewerbeamt", "wohngeldstelle"):
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:01057005&kind={kind}")
        card = r.get("resolved") or {}
        if (card.get("id") != 2447 or card.get("street") != "Bornhöveder Landstraße 40"
                or not (card.get("contact_source") or {}).get("sha256")
                or card.get("lat") is not None or card.get("lon") is not None):
            yield f"Wankendorf {kind} must use the relocated office"


def municipal_services(db, binary, path):
    social = ("sozialamt", "sgb12_kap3_ortlich", "sgb12_kap4", "sgb12_kap5_9_ortlich")
    asylum = ("asylblg_behoerde", "asylblg_grund", "asylblg_analog")
    # Distinguish the independent city from the neighbouring Landkreis.
    # The portal's generic city card used to send every task to Bierstraße 28.
    city = {}
    for matter, building, unit, inbox in [
            ("buergeramt", 2, "Bürgeramt", "buergeramt"),
            ("standesamt", 2, "Standesamt", "standesamt"),
            ("jugendamt", 2, "Kinder, Jugendliche und Familien", "kinderjugendfamilien"),
            ("wohngeldstelle", 5, "50-31", "wohngeld"),
            ("sozialamt", 5, "Soziales", "sozialamt"),
            ("sgb12_kap3_ortlich", 5, "50-21", "sozialamt"),
            ("sgb12_kap4", 5, "50-32", "grundsicherung"),
            ("sgb12_kap5_9_ortlich", 5, "Soziales", "sozialamt"),
            *((task, 5, "50-21", "sozialamt") for task in asylum)]:
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:03404000&kind={matter}")
        a = r.get("resolved") or {}
        city[matter] = a.get("id")
        if (unit not in a.get("name", "") or (a.get("body") or {}).get("key") != "03404000"
                or a.get("street") != f"Natruper-Tor-Wall {building}" or a.get("plz") != "49076"
                or a.get("email") != f"{inbox}@osnabrueck.de"
                or not (a.get("contact_source") or {}).get("sha256")):
            yield f"Osnabrück city {matter} needs its published department and location"
    if len(set(city.values())) != 7 or any(city[k] != city[social[1]] for k in asylum):
        yield "Osnabrück must distinguish seven offices and share only the relevant units"
    for district, count, work in [("05374", 13, social), ("03459", 34, (*social, *asylum)),
                                   ("07137", 87, (*social[:-1], *asylum))]:
        for kind in work:
            outline = db.execute("""
                SELECT g.ags, count(c.authority_id),
                       sum(b.body_key = CASE WHEN substr(g.ars,6,1)='5' THEN substr(g.ars,1,9) ELSE g.ags END)
                  FROM gemeinde g
                  LEFT JOIN competence c ON c.area=g.ags AND c.level='gemeinde' AND c.rank=0 AND c.kind=?
                  LEFT JOIN authority_body b ON b.authority_id=c.authority_id
                 WHERE g.kreis_ags=? GROUP BY g.ags
            """, (kind, district)).fetchall()
            bad = [ags for ags, n, local in outline if n != 1 or local != 1]
            if len(outline) != count or bad:
                yield f"{kind} in {district} should identify the local office, mismatches {len(bad)} of {count}"
    # The 2026 Mayen-Koblenz ordinances distinguish ordinary social assistance,
    # special cases and non-delegated chapters. Local help is not universal.
    for matter, page, words in [
            ("sgb12_kap3_ortlich", 14, ("SGB IX", "§ 27c", "Pflege", "Schulbedarf")),
            ("sgb12_kap4", 14, ("SGB IX", "Monat", "Wohnform")),
            ("asylblg_grund", 17, ("§ 4", "Schulbedarf", "Kreisverwaltung")),
            ("asylblg_analog", 17, ("vergleichbar", "§ 2", "SGB XII", "Kreisverwaltung"))]:
        for code in ("07137068", "07137203", "07137001", "07137201"):
            r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind={matter}")
            assignment = (r.get("assignments") or [{}])[0]
            review = (assignment.get("evidence") or [{}])[0].get("territory_review") or {}
            sources = [review.get("source") or {}, *review.get("supporting_sources", [])]
            if not any(s.get("url", "").endswith(f"#page={page}") and s.get("sha256") for s in sources):
                yield f"{code} {matter} needs the current delegation ordinance"
            if not all(date in review.get("source_note", "") for date in ("15.12.2025", "15.12.2026")):
                yield f"{code} {matter} should flag the date discrepancy in the SGB XII preamble"
            if (any(s not in review.get("scope", "") for s in words)
                    or not any(f["code"] == "delegated_benefit_scope" for f in assignment.get("unresolved_facts", []))):
                yield f"{code} {matter} must disclose exceptions to delegation"
            if code == "07137201" and matter.startswith("asylblg") and (
                    r.get("resolved") or {}).get("resolution_level") != "administration":
                yield "Rhein-Mosel should only give the general address for asylum benefits"
    untouched = db.execute("""
        SELECT count(*), count(DISTINCT g.ags), sum(b.body_key = '07137')
        FROM gemeinde g JOIN competence c ON c.area=g.ags JOIN authority_body b ON b.authority_id=c.authority_id
        WHERE g.kreis_ags='07137' AND c.rank=0 AND c.kind='sgb12_kap5_9_ortlich'
    """).fetchone()
    if untouched != (87, 87, 87):
        yield "Mayen-Koblenz local delegation must not include all of chapters V to IX"
    for code, street in [("05374016", "Bahnhofsplatz 14"), ("05374040", "Hauptstraße 12"),
                         ("03459030", "Markt 1"), ("03459014", "Hasestraße 11")]:
        answer = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind=sgb12_kap4")
        if (answer.get("resolved") or {}).get("street") != street:
            yield f"{code} should list the office for regular benefits at {street}"
    for number, body in [(22743, "034595401"), (22744, "03459024")]:
        card = ask(binary, path, f"/authorities/{number}")
        owner = card.get("body") or {}
        if owner.get("key") != body or not (owner.get("source") or {}).get("sha256"):
            yield f"Published municipal office {number} should keep its number and show its administration"
    for code in ("05374024", "03459008"):
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind=sgb12_kap3_ortlich")
        if (r.get("resolved") or {}).get("resolution_level") != "administration":
            yield f"{code} should disclose a general municipal address for SGB XII"
    for kind in social:
        mapped = db.execute("""
            SELECT substr(g.ars,1,9), c.authority_id, count(*), count(DISTINCT g.ags)
              FROM gemeinde g
              JOIN competence c ON c.area=g.ags AND c.level='gemeinde' AND c.rank=0
              JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
             WHERE g.kreis_ags='07232' AND c.kind=? GROUP BY 1,2
        """, (kind,)).fetchall()
        targets = {"072320018": (9671, 1), "072325001": (7725, 43), "072325005": (7719, 65),
                   "072325006": (22694, 44), "072325007": (7722, 9), "072325008": (22693, 71)}
        if sorted(mapped) != sorted((k, 20862 if kind == social[-1] else office, n, n)
                                    for k, (office, n) in targets.items()):
            yield f"Bitburg-Prüm should distinguish regular delegated {kind} from county services in all 233 towns"
    for code in ("07232018", "07232201", "07232001", "07232202", "07232006", "07232009"):
        r = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind=sgb12_kap4")
        proof = (r.get("assignments") or [{}])[0].get("evidence", [{}])[0].get("territory_review") or {}
        if any(s not in proof.get("scope", "") for s in ("Eingliederungshilfe", "13-02", "Monat")):
            yield f"{code} should preserve the SGB IX exception and transition period"
    r = ask(binary, path, "/resolve/competence?place_id=place:ags:07232018&kind=sgb12_kap4"
            "&facility=stationaer&benefit_chapter=4")
    if r.get("resolved_kind") != "sgb12_ueberortlich":
        yield "A municipal delegation must not replace the existing RP institutional route"
    for kind in (*social, "wohngeldstelle", "jobcenter"):
        expected = 25603 if kind == "jobcenter" else 20675
        ids = db.execute("SELECT authority_id FROM competence WHERE rank=0 AND area='05958012' AND kind=?",
                         (kind,)).fetchall()
        if ids != [(expected,)]:
            yield f"Brilon should route {kind} to its designated service"
    for kind in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog"):
        for code, number in [("05170020", 4005), ("05512000", 4343), ("05570016", 4501),
                             ("05958012", 20675), ("05962056", 4859), ("05162008", 3949)]:
            found = db.execute("""
                SELECT c.authority_id, b.body_key FROM competence c
                LEFT JOIN authority_body b ON b.authority_id=c.authority_id
                WHERE c.rank=0 AND c.area=? AND c.kind=?
            """, (code, kind)).fetchall()
            if found != [(number, code)]:
                yield f"{code} should use the designated municipal service for {kind}"
        r = ask(binary, path, f"/resolve/authority?ags=05170008&kind={kind}")
        card = r.get("resolved") or {}
        if ("Fachdienst 7.4" not in card.get("name", "")
                or card.get("street") != "Wilhelm-Lantermann-Straße 65"):
            yield f"Dinslaken should list the department instead of four individual employees for {kind}"


def check(db, binary, path):
    outdated = db.execute("""
        SELECT count(DISTINCT a.id) FROM authority a JOIN competence c ON c.authority_id=a.id
        WHERE a.source='pvog' AND a.valid_to IS NULL AND c.rank=0
          AND c.kind='buergeramt' AND a.fetched_at='2026-12-21'
    """).fetchone()[0]
    if outdated:
        yield f"{outdated} current identity-card offices missed the contact refresh"
    for identifier, zip_code, street in [(21853, "97616", "Rathausgasse 2"), (11770, "72644", "Rathausgasse 3")]:
        r = ask(binary, path, f"/authorities/{identifier}")
        if r.get("plz") != zip_code or r.get("street") != street or r.get("fetched_at") != "2026-12-23":
            yield f"{identifier} should use the complete PVOG street, independently of the mailing postcode"
    if db.execute("""SELECT 1 FROM authority WHERE valid_to IS NULL AND
                  (plz='00000' OR lower(street) IN ('keine straße', 'keine strasse'))""").fetchone():
        yield "A dummy postcode or street escaped contact cleanup"
    yield from municipal_housing(db, binary, path)
    yield from housing_boundaries(db, binary, path)
    yield from housing_roles(db, binary, path)
    yield from municipal_services(db, binary, path)
    yield from rheinland_pfalz_delegations(db, binary, path)
    yield from north_social_offices(db, binary, path)
    yield from local_address_reviews(db, binary, path)
    yield from city_service_locations(db, binary, path)
    yield from postal_contacts(db, binary, path)
    yield from department_contacts(db, binary, path)
    yield from north_rhine_westphalia(db, binary, path)
    yield from lower_saxony(db, binary, path)
    for number, body in [(2257, "01053"), (2581, "01060004"), (2946, "03251"),
                         (3982, "05170"), (4634, "05766020"), (4636, "05766020"),
                         (20675, "05958012"), (3949, "05162008"), (23371, "05154012"),
                         (4463, "05566032"), (4583, "05758028"),
                         (6465, "15091"), (8090, "08136"), (21131, "14522"),
                         (23707, "13076")]:
        card = ask(binary, path, f"/authorities/{number}")
        owner = card.get("body") or {}
        proof = owner.get("source") or {}
        if (owner.get("key") != body or owner.get("assignment_basis") != "published_department"
                or not card.get("name_in_register") or len(proof.get("sha256", "")) != 64
                or not proof.get("url", "").startswith("https://")):
            yield f"{number} lacks the verified published office of {body}"
        if number == 2581 and (owner.get("administration") or {}).get("email") != "zentrale@badbramstedt.de":
            yield "The Bad Bramstedt municipal address should follow the town's public contact page"
    for ags, expected in [("05766020", "Stadt Detmold - 4.1.20 Asylleistungen und Wohngeld"),
                          ("03355022", "Hansestadt Lüneburg - Asylbewerberleistungen")]:
        for kind in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog"):
            result = ask(binary, path, f"/resolve/authority?ags={ags}&kind={kind}")
            card = result.get("resolved") or {}
            if card.get("name") != expected:
                yield f"{ags} should use the current department for {kind}"
            if ags == "03355022" and (card.get("street") != "Neue Sülze 31"
                                      or (card.get("email") or "").lower() != "asylbewerberleistungen@stadt.lueneburg.de"):
                yield f"{ags} should use the city contact for {kind}"
    for body, mail in [("08236040", "stadtpost@stadt-muehlacker.de"),
                       ("08315074", "stadt@muellheim.de")]:
        result = db.execute("""
            SELECT a.email,c.email_source FROM administration a JOIN administration_contact_source c
            ON c.body_key=a.key WHERE a.key=?
        """, (body,)).fetchone()
        if not result or result[0] != mail or "sha256" not in result[1]:
            yield f"{body} is missing the current administrative mailbox"
    yield from coverage(db)
    yield from asyl_departments(db, binary, path)
    for ags in ("09177142", "09177144"):
        response = ask(binary, path, f"/resolve/authority?ags={ags}&kind=standesamt")
        office = response.get("resolved") or {}
        if (office.get("external_ids", {}).get("pvog_oe") != "L100042.OE.302988_1"
                or office.get("phone") != "+49 8122 9759-17"
                or office.get("email") != "ordnungsamt@vg-hoerlkofen.de"):
            yield f"{ags} should use the registry desk at Rathaus Hörlkofen, not two copies of that building"
    orphaned = db.execute("""
        SELECT count(*) FROM authority_edge e WHERE e.source='pvog' AND e.relation='supervision'
          AND e.note='asylblg: übergeordnete Behörde' AND e.matter IS NULL
          AND NOT EXISTS (SELECT 1 FROM competence c WHERE c.authority_id=e.from_authority
                          AND c.kind='asylblg_behoerde' AND c.rank=0)
    """).fetchone()[0]
    if orphaned:
        yield f"{orphaned} supervisory links inferred from AsylbLG assignments that no longer exist"
    retired = db.execute("""
        SELECT valid_to FROM authority a JOIN authority_external_id x ON x.authority_id=a.id
        WHERE x.scheme='pvog_oe' AND x.value='L100042.OE.242260'
    """).fetchall()
    if len(retired) != 1 or not retired[0][0]:
        yield "withdrawn Rhön-Grabfeld office must be closed and remain in the register"
    yield from pritzwalk(db, binary, path)
    yield from repeated_listings(db, binary, path)
    yield from housing_contacts(binary, path)
    yield from administration_contacts(binary, path)
    yield from service_reviews(db, binary, path)
    yield from providers(db, binary, path)
    yield from bavaria(db, binary, path)
    yield from contacts(binary, path)
    yield from trade(db, binary, path)
    duplicates = db.execute("""
        SELECT c.kind,c.level,c.area,e.value
        FROM competence c JOIN authority a ON a.id=c.authority_id
        JOIN authority_external_id e ON e.authority_id=a.id AND e.scheme='pvog_oe'
        WHERE c.rank=0 AND a.valid_to IS NULL
        GROUP BY c.kind,c.level,c.area,e.value HAVING count(DISTINCT a.id)>1
        ORDER BY 1,2,3,4
    """).fetchall()
    if duplicates:
        yield f"{len(duplicates)} duplicate office assignments, including {duplicates[:3]}"

    # A supervisor, a closed office or a withdrawn search hit cannot make two local offices.
    warned = {(row[0], row[1]) for row in db.execute("""
        SELECT scope_key, matter FROM caveat WHERE scope_level='gemeinde' AND source IN ('pvog','taper')
        AND matter IN ('asylblg_behoerde','asylblg_grund','asylblg_analog') AND severity='warn' AND text_de LIKE '%mehrere Stellen verzeichnet%'
    """)}
    multiple = {(row[0], row[1]) for row in db.execute("""
        WITH offices AS (
            SELECT c.level,c.area,a.id,c.kind FROM competence c JOIN authority a ON a.id=c.authority_id
            WHERE a.valid_to IS NULL AND c.rank=0 AND c.conditions IS NULL
             AND c.kind IN ('asylblg_behoerde','asylblg_grund','asylblg_analog')
        ), matches AS (
            SELECT area AS ags, id, kind FROM offices WHERE level='gemeinde'
            UNION ALL SELECT g.ags,id,c.kind FROM gemeinde g JOIN offices c ON g.kreis_ags=c.area WHERE c.level='kreis'
            UNION ALL SELECT g.ags,id,c.kind FROM gemeinde g JOIN offices c ON substr(g.ags,1,2)=c.area WHERE c.level='land'
            UNION ALL SELECT p.ags,id,c.kind FROM gemeinde_plz p JOIN offices c ON p.plz=c.area WHERE c.level='plz'
        )
        SELECT m.ags,m.kind FROM matches m JOIN gemeinde g ON g.ags=m.ags
        WHERE coalesce(g.kind,'') NOT LIKE '%(unbewohnt)%' GROUP BY m.ags,m.kind HAVING count(DISTINCT m.id)>1
    """)}
    # Only a dated decision for this exact municipality and benefit can
    # move an otherwise active observation out of the primary answer.
    if db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='service_review'").fetchone():
        for ags, kind, n, plan in db.execute(
            "SELECT ags,kind,primary_count,plan FROM service_review WHERE kind LIKE 'asylblg_%'"
        ):
            offices = json.loads(plan)["offices"]
            if n != sum(o["function"] == "primary_office" for o in offices):
                yield f"{ags} {kind} disagrees with its reviewed office roles"
            if n == 1:
                if (ags, kind) not in multiple or any(o.get("conditions") for o in offices):
                    yield f"{ags} {kind} reduced without multiple unconditional assignments"
                multiple.discard((ags, kind))
    for label, places in (("stale", warned - multiple), ("missing", multiple - warned)):
        if places:
            yield f"{len(places)} {label} AsylbLG ambiguity warnings, including {sorted(places)[:5]}"

    for matter in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog"):
        for code, expected in (("01053007", True), ("09372112", False),
                               ("11000000", matter == "asylblg_behoerde")):
            response = ask(binary, path, f"/resolve/competence?place_id=place:ags:{code}&kind={matter}")
            seen = sum("mehrere Stellen verzeichnet" in e["text_de"] for e in response.get("caveats", []))
            if seen != int(expected):
                yield f"{matter} in {code} must have {int(expected)} applicable ambiguity notice(s), saw {seen}"

    # Municipal service 99107029017000, roles 01/02 in the archived PVOG responses.
    for ags, oe in [
        ("07140001", "L100039.OE.338056744"),  # Alterkülz, unit 22.2, not immigration unit 31.1
        ("07111000", "L100039.OE.322403587"),  # Koblenz
        ("08111000", "L100022.OE.6058873"),    # Stuttgart
        ("08115001", "L100022.OE.6042353"),    # Aidlingen
        ("09372112", "L100042.OE.53347"),      # Cham, the reception facility is a separate task
        ("09575112", "L100042.OE.40399"),      # Neustadt, same department in both portals
        ("09779111", "L100042.OE.247905"),     # Donau-Ries, Team 503
        ("15081026", "L100008.OE.18024796"),   # Apenburg-Winterfeld
    ]:
        for kind in ("asylblg_behoerde", "asylblg_grund", "asylblg_analog"):
            route = f"/resolve/competence?place_id=place:ags:{ags}&kind={kind}&facility=none"
            answer = ask(binary, path, route)
            office = answer.get("resolved") or {}
            if answer["status"] != "ok" or office.get("external_ids", {}).get("pvog_oe") != oe:
                yield f"{route} expected {oe}, got {answer['status']} {office.get('name')}"

    for kreis, expected in [("09372", 13360), ("09575", 16464), ("09779", 15899)]:
        # Cover the full district. A single municipality cannot vouch for the others.
        bad = db.execute("""
            SELECT g.ags, k.kind FROM gemeinde g
            CROSS JOIN (SELECT 'asylblg_behoerde' AS kind UNION ALL SELECT 'asylblg_grund'
                        UNION ALL SELECT 'asylblg_analog') k
            LEFT JOIN competence c ON c.area IN (g.ags,g.kreis_ags) AND c.kind=k.kind AND c.rank=0
            LEFT JOIN authority a ON a.id=c.authority_id AND a.valid_to IS NULL
            WHERE g.kreis_ags=? AND coalesce(g.kind,'') NOT LIKE '%(unbewohnt)%'
            GROUP BY g.ags,k.kind HAVING count(DISTINCT a.id)<>1 OR min(a.id)<>?
        """, (kreis, expected)).fetchall()
        if bad:
            yield f"{kreis} expected original card {expected} for all municipalities, failures {len(bad)}"
    route = "/resolve/competence?place_id=place:ags:09372112&kind=asylblg_aufnahme&facility=land_aufnahme"
    intake = ask(binary, path, route)
    if (intake.get("resolved") or {}).get("name") != "Regierung der Oberpfalz":
        yield "Cham lost its separate reception facility assignment"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True)
    parser.add_argument("--db", required=True, type=pathlib.Path)
    args = parser.parse_args()
    db = sqlite3.connect(args.db.resolve().as_uri() + "?mode=ro", uri=True)
    errors = list(check(db, args.binary, str(args.db)))
    for error in errors:
        print("FAIL", error)
    if errors:
        sys.exit(1)
    print("PVOG refresh checks passed")


if __name__ == "__main__":
    main()
