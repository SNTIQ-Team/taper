"""Check reviewed service boundaries using the public resolver on a rebuilt register."""
import argparse
import pathlib

from check_benefits import ask


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=pathlib.Path)
    parser.add_argument("--db", required=True, type=pathlib.Path)
    args = parser.parse_args()
    checks = []

    def resolve(ags, kind="wohngeldstelle", facts=""):
        query = f"/resolve/competence?place_id=place:ags:{ags}&kind={kind}{facts}"
        b = ask(args.binary, args.db, query)
        checks.append(query)
        return b

    def review(ags, kind, expected, other=(), intake=(), facts=""):
        b = resolve(ags, kind, facts)
        p = b.get("service_review") or {}
        assert p.get("ags") == ags and p.get("kind") == kind, (ags, kind, p)
        assert p["scope_de"] in b["warnings"]
        assert p["sources"] and len(p["sources"][0]["sha256"]) == 64
        assert p["reviewed_on"] == "2026-12-24"
        assert b["total"] == len(expected)
        assert b["status"] == ("ok" if len(expected) == 1 else "ambiguous_identity")
        main = [b["resolved"]] if b.get("resolved") else b["candidates"]
        assert {o["id"] for o in main} == set(expected), (ags, kind)
        assert {o["id"] for o in b.get("related_offices", [])} == set(other)
        assert {o["id"] for o in b.get("filing_offices", [])} == set(intake)
        assert all(o.get("service_role") for o in main)
        assert all(a["function"] != "primary_office" for a in b["assignments"]
                   if a["authority_id"] in set(other) | set(intake))
        assert any(e.get("service_review") for e in b["evidence"])
        return b

    w = "wohngeldstelle"
    a, g, n = "asylblg_behoerde", "asylblg_grund", "asylblg_analog"
    # The Samtgemeinde accepts housing applications for forwarding. All
    # county branches survive and the municipal desk never decides a case.
    for ags in ("03357013","03357018","03357021","03357057"):
        b = review(ags, w, [3247, 3249], intake=[3270])
        desk = b["filing_offices"][0]
        assert desk["street"] == "Am Markt 4"
        assert desk["service_role"] == "filing" and desk["body"]["key"] == "033575408"
        assert desk["service_contact"]["phone"] == "04281 716-261"
        assert desk["service_contact"]["source"]["url"] == "https://www.zeven.de/Rathaus/Dienstleistungen/Wohngeld.html"
        assert "Weiterleitung" in b["service_review"]["scope_de"]
        assert any(o["id"] == 3247 and o["plz"] == "27432" for o in b["candidates"])
        for kind in (a, g, n):
            b = review(ags,kind,[3247,3249,3250])
            assert "Samtgemeinde Zeven" in b["service_review"]["scope_de"]
            assert "Bremervörde" in b["service_review"]["scope_de"]
        assert not resolve(ags,"buergeramt").get("service_review")
    for ags in ("03357001", "03357008", "03357039", "03357055"):
        for kind,main in ((w,[3247,3249]),(a,[3247,3249,3250])):
            b = review(ags,kind,main)
            assert all("zeven.de/" not in x["url"] for x in b["service_review"]["sources"])

    # A full listing for Friedrichskoog names both the general Kreis entry and
    # Fachdienst 110 at the same address. Keep the local office in Marne too.
    for kind in (a, g, n):
        b = review("01051034", kind, [2221, 2248], other=[2222])
        desk = next(o for o in b["candidates"] if o["id"] == 2221)
        assert desk["name"].startswith("Kreis Dithmarschen - Fachdienst 110")
        assert desk["body"]["key"] == "01051"
        assert desk["service_contact"]["email"] == "fd-soziale-teilhabe@dithmarschen.de"
        assert desk["service_contact"]["source"]["url"].endswith("detail?q=L100012.OE.265484014")
        assert desk["service_contact"]["visiting_address"]["street"] == "Stettiner Straße 30"
        assert any("ars=010515166034&lbId=L100012.LB.8970307" in s["url"]
                   for s in desk["service_contact"]["additional_sources"])
        assert b["related_offices"][0]["service_role"] == "parent"
        assert any(o["id"] == 2248 and o["city"] == "Marne" for o in b["candidates"])

    # Aachen has two different back-office teams at Hackländerstraße and six
    # district desks. Brand provides forms only for the owner subsidy.
    ac = review("05334002", w, [20367, 20369, 20371, 20373, 20377, 20378, 20384, 20385], other=[20366])
    desks = {o["id"]: o for o in ac["candidates"]}
    assert "Vordruck" in desks[20367]["service_contact"]["scope"]
    assert "Lastenzuschuss" in desks[20367]["service_contact"]["scope"]
    for i, unit in ((20384,"47379"), (20385,"5359780")):
        specific = desks[i]["service_contact"]
        assert specific["source"]["url"].endswith("/einrichtung/" + unit + "/show")
        assert specific["email"] == "wohngeld@mail.aachen.de"
        assert "Aachen-Mitte" in specific["scope"] and "Lastenzuschuss" in specific["scope"]
    assert len({o["service_contact"]["source"]["url"] for o in ac["candidates"]}) == 8
    # Same body, distinct offices. No implicit default branch, even for one postcode.
    b = review("05711000", w, [20578, 20581, 20582], intake=[20579, 20580])
    assert len({o["street"] for o in b["candidates"] + b["filing_offices"]}) == 5
    review("03357001", w, [3247, 3249])
    review("03357057", a, [3247, 3249, 3250])
    # The city of Isny accepts applications in the social affairs office.
    # The two district branches keep casework. The local BürgerBüro and
    # Standesamt share an address, but neither is the municipal intake desk.
    b = review("08436049", w, [8616, 20987], intake=[25792])
    town = b["filing_offices"][0]
    assert town["street"] == "Wassertorstraße 1-3" and town["plz"] == "88316"
    assert town["body"]["key"] == "08436049" and town["service_role"] == "filing"
    desk = town["service_contact"]
    assert desk["phone"] == "07562 984-173"
    assert "Zimmer 214" in desk["scope"] and "Termin" in desk["scope"]
    assert "Sozialamt" in b["service_review"]["scope_de"]
    assert any("haeufigsten-fragen" in x["url"] for x in desk["additional_sources"])
    assert resolve("08436049", "buergeramt")["resolved"]["id"] == 25088
    # One municipality, two town halls. Forwarding at either address must
    # neither create a third deciding office nor absorb the second location.
    b = review("08436096", w, [8616, 20987], intake=[11292, 25793])
    offices = {o["street"]: o for o in b["filing_offices"]}
    assert set(offices) == {"Schwommengasse 2", "Rathausstraße 2"}
    for street, ident, phone, title in (
        ("Schwommengasse 2", 11292, "07502 954-0", "Blitzenreute"),
        ("Rathausstraße 2", 25793, "07502 954-50", "Fronhofen"),
    ):
        card = offices[street]
        assert card["id"] == ident and card["service_role"] == "filing"
        assert card["body"]["key"] == "08436096" and card["plz"] == "88273"
        contact = card["service_contact"]
        assert contact["phone"] == phone and title in contact["scope"]
        assert contact["visiting_address"]["street"] == street
        assert contact["source"]["url"].endswith("/verwaltung/kontakt-oeffnungszeiten")
        assert any(p["url"].endswith("/aus-dem-rathaus") for p in contact["additional_sources"])
    assert "Weiterleitung" in b["service_review"]["scope_de"]
    assert resolve("08436096", "buergeramt")["resolved"]["id"] == 11292
    for ags in ("08436049", "08436096"):
        case = resolve(ags, a)
        assert case["resolved"]["id"] == 8614 and not case.get("filing_offices")
    for ags in ("08436001", "08436004", "08436087", "08436083"):
        other = review(ags, w, [8616, 20987])
        assert not other.get("filing_offices")
        assert not any("fronreute.de" in p["url"] or "isny.de" in p["url"]
                       for p in other["service_review"]["sources"])
    # A phone listing gives a local choice for an enquiry. It cannot
    # establish application intake at a particular counter.
    for ags, hint in (("08436004", "07565 980018"), ("08436087", "9403-13"),
                      ("08436094", "Ordnungsamt")):
        case = review(ags, w, [8616, 20987])
        assert hint in case["service_review"]["scope_de"]
        assert not case.get("filing_offices")
        assert hint not in review("08436001", w, [8616, 20987])["service_review"]["scope_de"]
    review("01058026", w, [2487, 20109], other=[2486, 20107, 20108])
    review("01058003", a, [2458, 2468], other=[2467])
    b = review("01058007", g, [2458, 2475])
    # The local desk explicitly processes applications, while the district
    # retains responsibilities of its own. Neither can be dropped.
    assert {o["id"]:o["service_role"] for o in b["candidates"]} == {2475:"casework",2458:"district"}
    assert "Krankheit" in b["service_review"]["scope_de"]
    assert any(o["service_contact"]["phone"].endswith("5106") for o in b["candidates"] if o["id"] == 2475)
    b = review("01053025", a, [2257,2284])
    desk = next(o for o in b["candidates"] if o["id"] == 2284)["service_contact"]
    assert desk["source"]["url"] != desk["additional_sources"][0]["url"]
    for ags in ("01058007","01053001","06413000","07340008","11000000"):
        initial = resolve(ags, g, "&facility=land_aufnahme&months_of_stay=5")
        assert initial["resolved_kind"] == "asylblg_aufnahme"
        assert not initial.get("service_review") and not initial.get("related_offices")
    review("07132001", a, [6025, 6026])
    # Halle lists two municipal teams. A different question about state
    # reception cannot borrow either one or silently pick another town.
    review("15002000", a, [6715, 6716], other=[6717])
    land = "&facility=land_aufnahme&months_of_stay=5"
    for requested in (a, g, n):
        b = resolve("15002000", requested, land)
        assert b["status"] == "not_found_in_searched_scope"
        assert not b.get("resolved_kind") and not b["total"] and not b.get("service_review")
        assert not b["candidates"] and not b.get("related_offices")
        assert b["routing"]["attempted_kind"] == "asylblg_aufnahme"
        assert b["routing"]["rules"] == []
        assert [r["rule_id"] for r in b["routing"]["attempted_rules"]] == ["asylblg-land-reception"]
        assert "asylblg_aufnahme" in b["warnings"][0]
        assert "Standort" in b["warnings"][0]
        assert any(c["matter"] == "asylblg_aufnahme" for c in b["caveats"])
        assert all(c["matter"] != requested for c in b["caveats"])
        assert all("no routing rule" not in msg for msg in b["warnings"])
        assert b["place_rule"] == resolve("15002000", "asylblg_aufnahme")["place_rule"]
    b = resolve("15085135", a, land)
    assert b["resolved_kind"] == "asylblg_aufnahme" and b["resolved"]["id"] == 20051
    assert "attempted_kind" not in b["routing"]
    assert not b.get("service_review")
    # Stendal's reception team and regular county desk are in the same
    # building. Neither its visitor address nor its post goes to the camp.
    regular = resolve("15090535", a)["resolved"]
    b = resolve("15090535", a, land)
    assert b["resolved_kind"] == "asylblg_aufnahme"
    lae = b["resolved"]
    assert "Landesaufnahmeeinrichtung" in lae["name"]
    assert lae["id"] != regular["id"] and lae["street"] == regular["street"] == "Wendstraße 30"
    assert lae["postal_address"].startswith("Hospitalstraße 1-2")
    assert lae["body"]["key"] == regular["body"]["key"] == "15090"
    assert lae["phone"].endswith("8047")
    assert any("Stendal" in m and "Standort" in m for m in b["warnings"])
    assert b["assignments"][0]["legal_basis"][0]["url"].startswith("https://www.landesrecht.sachsen-anhalt.de/")
    proof = next(e["territory_review"] for e in b["evidence"] if e.get("territory_review"))
    assert "mi.sachsen-anhalt.de" in proof["source"]["url"]
    assert "landkreis-stendal.de" in proof["supporting_sources"][0]["url"]
    assert all(len(s["sha256"]) == 64 for s in [proof["source"], *proof["supporting_sources"]])
    assert resolve("15090535", "asylblg_aufnahme")["resolved"]["id"] == lae["id"]
    assert resolve("15090535", g, "&facility=none&months_of_stay=5")["resolved"]["id"] == regular["id"]
    # No extension of the city's LAE desk to the rest of the district.
    assert not resolve("15090007", a, land).get("resolved")
    for kind in (g, n, a):
        b = review("09271111", kind, [17944, 17966])
        offices = {o["id"]: o for o in b["candidates"]}
        assert offices[17944]["service_contact"]["visiting_address"]["street"] == "Stadtfeldstraße 11"
        assert offices[17944]["street"] == "Herrenstr. 18"
        assert "service_contact" not in offices[17966]
    # The BayernPortal groups #18034 under education and participation.
    # Both Wohngeld desks have the same room and a common phone extension.
    for ags in ("09271111", "09271119"):
        b = review(ags, w, [18020, 18021], other=[18034])
        units = {o["id"]: o for o in b["candidates"]}
        assert b["ambiguity"] == "unit_of_one_body"
        assert b["competent_body"]["key"] == "09271"
        assert "Miet- und Lastenzuschuss" in units[18020]["name"]
        assert units[18020]["body"]["assignment_basis"] == "published_department"
        assert units[18020]["service_contact"]["phone"] == "0991/3100-289"
        assert "Heimbewohner" in units[18021]["name"]
        assert "3100-561" in units[18021]["service_contact"]["phone"]
        assert "Bildungs- und Teilhabepaket" in b["service_review"]["scope_de"]
    review("03455021", n, [3571], intake=[3567])
    # Never extend a delegation for § 3 to the district's reserved work.
    for ags, local, county in [("07340008", 7872, 7868), ("07138009", 7641, 7629)]:
        review(ags, a, [local, county])
        for facts in ("", "&facility=none&months_of_stay=5"):
            b = review(ags, g, [local], other=[county], facts=facts)
            assert not any("mehrere Stellen verzeichnet" in msg for msg in b["warnings"])
        assert "§ 4" in b["service_review"]["scope_de"]
    b = review("07340205", n, [7872], other=[7868])
    assert any(a["relation"] == "delegated_for" and a["authority_id"] == 7872
               for a in b["assignments"])
    review("07138009", n, [7629, 7641])
    review("07138009", n, [7629, 7641], facts="&facility=none&months_of_stay=42")
    mixed = resolve("07138009", g, "&facility=none")
    assert mixed["needs"] == ["months_of_stay"]
    assert {p["kind"] for p in mixed["service_reviews"]} == {g, n}
    assert {o["id"] for o in mixed["candidates"]} == {7629, 7641}
    assert {o["id"] for o in mixed.get("related_offices", [])}.isdisjoint({7629, 7641})
    assert {a["kind"]: set(a["authority_ids"]) for a in mixed["alternatives"]} == {
        g: {7641}, n: {7629, 7641}}
    for ags, county, counter in [
        ("08336004", 20965, 20966),
        ("03151010", 20128, 20129),
        ("03154024", 20132, 2747),
        ("03454001", 20220, 20221),
        ("03457006", 3606, 20234),
        ("16076012", 21216, 6119),
    ]:
        b = review(ags, w, [county], intake=[counter])
        assert any(a["relation"] == "accepts_application_for" and a["authority_id"] == counter
                   for a in b["assignments"])
    b = review("13074010", w, [21093], other=[7288])
    assert b["resolved"]["service_contact"]["email"] == "wohngeld@grevesmuehlen.de"
    review("13073002", w, [7318], other=[21073])
    review("13071005", w, [21048], other=[7410])
    for kind in ("sozialamt", "buergeramt", "jobcenter"):
        assert not resolve("13074010", kind).get("service_review")
    # A desk confirmed by the actual authority can be missing entirely in the
    # service feed. Keep each former result and use the exact office in scope.
    for kind in (a, g, n):
        b = review("03460002", kind, [3712], other=[3713, 24920])
        assert b["resolved"]["name"] == "Stadt Damme"
        assert "Gesundheitsamt" in b["service_review"]["scope_de"]
        entry = next(o for o in b["service_review"]["offices"] if o["authority_id"] == 3712)
        assert entry["source_ref"] == "service-review:A041:L100040.OE.8741575"
        b = review("01055044", kind, [22653], other=[2348, 2382])
        assert b["resolved"]["city"] == "Ratekau"
        assert b["resolved"]["service_contact"]["email"] == "afsh-ratekau@kreis-oh.de"
    b = review("03460002", w, [3712], other=[3713])
    assert b["resolved"]["service_role"] == "decision"
    assert all(not o["source_ref"].startswith("service-review:A041:") for o in b["service_review"]["offices"])
    b = review("06633020", a, [5808], other=[5841])
    assert b["resolved"]["service_contact"]["visiting_address"]["city"] == "Fuldabrück-Bergshausen"
    assert b["resolved"]["city"] != "Fuldabrück-Bergshausen"
    b = review("06434012", a, [5154], other=[5182])
    assert b["resolved"]["service_contact"]["email"] == "Leistung.asyl@hochtaunuskreis.de"
    # A directly published local office has no invented external OE number.
    # It supplements the dated observations in just one service family.
    for kind in (a, g, n):
        b = review("07336004", kind, [7823], other=[7829])
        assert b["resolved"]["service_contact"]["email"] == "Asylbewerberstelle@kv-kus.de"
        assert "Zimmer 140" in b["resolved"]["service_contact"]["scope"]
        b = review("03458014", kind, [25788], other=[3639, 3662])
        desk = b["resolved"]
        assert desk["street"] == "Am Markt 1"
        assert desk["email"] == "grundsicherung@wildeshausen.de"
        assert desk["service_role"] == "casework"
        assert {o["id"]: o["service_role"] for o in b["related_offices"]} == {3639: "provider", 3662: "other"}
        assert "Widersprüche" in b["service_review"]["scope_de"]
        assignments = {a["authority_id"]: a for a in b["assignments"]}
        assert assignments[25788]["relation"] == "handles_case_for"
        assert assignments[3639]["relation"] == "provider_for"
        assert assignments[3662]["relation"] == "also_listed_for"
        assert any(f["code"] == "decision_scope" for f in assignments[25788]["unresolved_facts"])
        b = review("05915000", kind, [25789], other=[4770, 4771])
        desk = b["resolved"]
        assert desk["street"] == "Sachsenweg 6"
        assert desk["email"] == "asylangelegenheiten@stadt.hamm.de"
        assert desk["body"]["assignment_basis"] == "published_department"
        assert desk["contact_source"]["sha256"] == b["service_review"]["sources"][0]["sha256"]
    b = review("16073076", w, [25790], intake=[6187], other=[21212])
    assert b["resolved"]["street"] == "Breitscheidstraße 133"
    assert b["resolved"]["phone"] == "03672 486-543"
    assert b["filing_offices"][0]["street"] == "Markt 7"
    assert b["resolved"]["service_role"] == "decision"
    review("16073077", w, [21213], other=[21212])
    review("13073055", w, [21082, 21083])
    review("01056049", w, [20094, 20100])
    review("01055033", w, [20088], other=[20086])
    review("08225115", w, [20936], intake=[20937])
    review("15082015", w, [21172], other=[21171])
    review("15082180", w, [21173], other=[21171])
    review("15086015", w, [6592], other=[21183])
    review("08117024", w, [9748], other=[20893])
    review("08117026", w, [20894], other=[20893])
    review("08117007", w, [20893], intake=[7940])
    review("08215066", w, [20928], intake=[10959])
    review("08425033", w, [11246], other=[20980])
    b = review("08118074", w, [7959], intake=[10832])
    assert b["resolved"]["street"] == "Hindenburgstraße 40"
    assert b["resolved"]["service_contact"]["visiting_address"]["street"] == "Hindenburgstraße 46"
    print(f"Checked {len(checks)} service and territory boundaries.")


if __name__ == "__main__":
    main()
