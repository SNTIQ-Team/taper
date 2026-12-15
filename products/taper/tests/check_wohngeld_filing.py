"""Replay the PVOG city/district conflicts against the December 2026 register."""
import argparse
from check_benefits import ask

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--binary', required=True)
parser.add_argument('--db', required=True)
args = parser.parse_args()
cases = [
    ('06635010', 'L100001.OE.365597057', 'L100001.OE.9040533'),
    ('07339041', 'L100039.OE.251098591', 'L100039.OE.208974454'),
    ('07338010', 'L100039.OE.208535114', 'L100039.OE.278957621'),
    ('06431001', 'L100001.OE.355716717', 'L100001.OE.9501587'),
    ('07132001', 'L100039.OE.204345251', 'L100039.OE.259130692'),
    ('07335002', 'L100039.OE.259248911', 'L100039.OE.262359531'),
    ('12064472', 'L100041.OE.113434457', 'L100041.OE.101664736'),
    ('07138045', 'L100039.OE.237850582', 'L100039.OE.208443859'),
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
for ags, decision, *filing in cases:
    for route in [f'/resolve/authority?kind=wohngeldstelle&ags={ags}',
                  f'/resolve/competence?place_id=place:ags:{ags}&kind=wohngeldstelle',
                  f'/resolve/authority?kind=wohngeldstelle&ags={ags}&as_of=2026-12-03']:
        b = ask(args.binary, args.db, route)
        assert b['status'] == 'ok', (route, b['status'])
        assert b['resolved']['external_ids']['pvog_oe'] == decision, route
        assert sorted(x['external_ids']['pvog_oe'] for x in b['filing_offices']) == sorted(filing), route
        assert len({a['assignment_id'] for a in b['assignments']}) == 1 + len(filing), route
        assert b['total'] == 1 and not b['candidates'] and not b['supervisory'], route
        assert {a['function'] for a in b['assignments']} == {'primary_office', 'application_intake'}, route
        assert all(a['evidence'] for a in b['assignments']), route
# District units, multiple branches, generic municipal contacts and incomplete territory proof.
ambiguous = ['07336001', '06433004', '06531001', '06534011', '06532006', '06532001',
             '06633023', '12061020', '12070296']
for ags in ambiguous:
    b = ask(args.binary, args.db, f'/resolve/authority?kind=wohngeldstelle&ags={ags}')
    assert b['status'] == 'ambiguous_identity' and not b.get('filing_offices'), (ags, b['status'])
print(f'{len(cases) * 3 + len(ambiguous)} Wohngeld role checks passed')
