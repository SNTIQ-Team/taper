"""Replay the PVOG city/district conflicts against the December 2026 register."""
import argparse
from check_benefits import ask
from reviewed_cases import has_refresh

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--binary', required=True)
parser.add_argument('--db', required=True)
args = parser.parse_args()
refreshed = has_refresh(args.db)
cases = [
    ('06635010', 'L100001.OE.365597057', 'L100001.OE.9040533'),
    ('07339041', 'L100039.OE.251098591', 'L100039.OE.208974454'),
    ('07338010', 'L100039.OE.208535114', 'L100039.OE.278957621'),
    ('06431001', 'L100001.OE.355716717', 'L100001.OE.9501587'),
    ('07132001', 'L100039.OE.204345251', 'L100039.OE.259130692'),
    ('07335002', 'L100039.OE.259248911', 'L100039.OE.262359531'),
    ('12064472', 'L100041.OE.113434457', 'L100041.OE.101664736'),
    ('07138045', 'L100039.OE.237850582', 'L100039.OE.208443859'),
    # In the Lahn-Dill-Kreis the Kreis decides for all but Wetzlar (list of the Regierungspräsidium Gießen of 4 December 2023).
    ('06532006', 'L100001.OE.9142009', 'L100001.OE.9115702'),
    ('06532013', 'L100001.OE.9142009', 'L100001.OE.382209446'),
    # The portal calls the unit of Aßlar only by its task. Its house and website are those of the town.
    ('06532001', 'L100001.OE.9142009', 'L100001.OE.9103510'),
    ('06633023', 'L100001.OE.386860553', 'L100001.OE.414024102'),
    # Whose office it is comes from its mail, website or house. By the law of Hessen the Kreis decides here.
    ('06433004', 'L100001.OE.390305704', 'L100001.OE.362187087'),
    ('06531001', 'L100001.OE.385173515', 'L100001.OE.9053781'),
    ('12070316', 'L100041.OE.124857710', 'L100041.OE.108388109'),
]
# Two municipal intake units may share one institution and address.
cases += [
    ('06431004', 'L100001.OE.355716717', 'L100001.OE.372979605'),
    ('07138003', 'L100039.OE.208443859', 'L100039.OE.230575348'),
    ('12065356', 'L100041.OE.117039342', 'L100041.OE.120012299'),
    ('12067124', 'L100041.OE.129938074', 'L100041.OE.108387108'),
    ('06432011', 'L100001.OE.386620593', 'L100001.OE.9026381', 'L100001.OE.375972522'),
    ('06635018', 'L100001.OE.365597057', 'L100001.OE.9194467', 'L100001.OE.9189627'),
    ('07137218', 'L100039.OE.316890755', 'L100039.OE.228806920', 'L100039.OE.228806942'),
]
if refreshed:
    # Baddeckenstedt explicitly receives and forwards to the Landkreis. In
    # Kirchhain the current state directory and service portal identify the
    # district Team Wohngeld, separate from the municipal Bürgerbüro.
    cases += [
        ('03158002', 'L100040.OE.351451544', 'L100040.OE.717002949'),
        ('06534011', 'L100001.OE.392562279', 'L100001.OE.9056123'),
        ('06435025', 'L100001.OE.10166436', 'L100001.OE.9193472'),
        ('06435023', 'L100001.OE.10166436', 'L100001.OE.9126855'),
        ('06435008', 'L100001.OE.10166436', 'L100001.OE.9220707'),
        ('12061020', 'L100041.OE.110370902', 'L100041.OE.108384682'),
        ('12061444', 'L100041.OE.110370902', 'L100041.OE.108388131'),
        ('12061540', 'L100041.OE.110370902', 'L100041.OE.108388162'),
        ('12069596', 'L100041.OE.116557340', 'L100041.OE.108388135'),
        ('12069632', 'L100041.OE.116557340', 'L100041.OE.108388152'),
        ('12070296', 'L100041.OE.124857710', 'L100041.OE.108388100'),
    ]
for ags, decision, *filing in cases:
    for route in [f'/resolve/authority?kind=wohngeldstelle&ags={ags}',
                  f'/resolve/competence?place_id=place:ags:{ags}&kind=wohngeldstelle',
                  f'/resolve/authority?kind=wohngeldstelle&ags={ags}&as_of=2026-12-03']:
        b = ask(args.binary, args.db, route)
        assert b['status'] == 'ok', (route, b['status'])
        assert b['resolved']['external_ids']['pvog_oe'] == decision, route
        intake_ids = []
        for office in b['filing_offices']:
            identifiers = office['external_ids']
            if 'former_pvog_oe' in identifiers:
                assert ags == '12070316' and 'pvog_oe' not in identifiers, route
                assert office['name'] == 'Stadt Pritzwalk - Bürgerservice', route
                assert office['provenance']['url'] == 'https://www.pritzwalk.de/seite/436774/wohngeldstelle.html', route
                intake_ids.append(identifiers['former_pvog_oe'])
            else:
                intake_ids.append(identifiers['pvog_oe'])
        assert sorted(intake_ids) == sorted(filing), route
        assert len({a['assignment_id'] for a in b['assignments']}) == 1 + len(filing), route
        assert b['total'] == 1 and not b['candidates'] and not b['supervisory'], route
        assert {a['function'] for a in b['assignments']} == {'primary_office', 'application_intake'}, route
        assert all(a['evidence'] for a in b['assignments']), route
# District units, multiple branches, generic municipal contacts and incomplete territory proof.
ambiguous = ['03357001', '08436001', '09271111']
if refreshed:
    # The published task list puts housing in Referat 40 in Kusel.
    kusel = ask(args.binary, args.db, '/resolve/authority?kind=wohngeldstelle&ags=07336001')
    assert kusel['status'] == 'ok' and not kusel.get('filing_offices')
    assert kusel['resolved']['external_ids']['pvog_oe'] == 'L100039.OE.254780655'
else:
    ambiguous.extend(['12061020', '12070296', '07336001', '06534011'])
for ags in ambiguous:
    b = ask(args.binary, args.db, f'/resolve/authority?kind=wohngeldstelle&ags={ags}')
    assert b['status'] == 'ambiguous_identity' and not b.get('filing_offices'), (ags, b['status'])
print(f'{len(cases) * 3 + len(ambiguous) + int(refreshed)} Wohngeld role checks passed')
