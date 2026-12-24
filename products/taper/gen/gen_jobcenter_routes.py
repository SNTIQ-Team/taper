#!/usr/bin/env python3
"""Regenerate the reviewed Taper cross-district set from the PVOG and BA receipts.
No network. Reads a directory with jobcenter-current/{manifest.jsonl,<by URL>}
and ba-replay/2026-12-21/zuordnung.jsonl. Writes the checked JSON to stdout.
"""
from pathlib import Path
from hashlib import sha256
from urllib.parse import parse_qs, urlparse
import json
import sys

# District, BA provider, former choice, verified choice and a separate source
# confirming the provider or branch. Never use the response order as evidence.
REVIEW = {
    '08125': ('62704', 'L100022.OE.6009177', 'L100022.OE.6009168',
              'https://www.landkreis-heilbronn.de/jobcenter-info-leistung-ehrenamtliche-pdf.19236.htm#page=28',
              {'08125048': 'Jagsthausen'}),
    '08136': ('61146', 'L100022.OE.6012365', 'L100022.OE.6033527',
              'https://newsroom.ostalbkreis.de/jobcenter-ostalbkreis-geschaeftsstelle-ellwangen',
              {'08136035': 'Jagstzell', '08136060': 'Rosenberg'}),
    '09377': ('75104', 'L100042.OE.69365', 'L100042.OE.69358',
              'https://dserver.bundestag.de/btd/18/043/1804378.pdf#page=43',
              {'09377113': 'Brand', '09377115': 'Ebnath', '09377131': 'Konnersreuth',
               '09377143': 'Neusorg', '09377145': 'Pechbrunn', '09377148': 'Pullenreuth',
               '09377157': 'Waldershof'}),
}
DAY = '2026-12-21'

def generate(root):
    captures = root / 'jobcenter-current'
    ba = list(map(json.loads, (root / 'ba-replay' / DAY / 'zuordnung.jsonl').read_text().splitlines()))
    checked = {}
    for rec in map(json.loads, (captures/'manifest.jsonl').read_text().splitlines()):
        url = rec['url']
        assert url.startswith('https://pvog.fitko.net/suchdienst/api/v2/organisationunits/titles?')
        args = parse_qs(urlparse(url).query)
        ars, = args['ars']
        service, = args['lbId']
        ags = ars[:5]+ars[-3:]
        district = ars[:5]
        number, old, target, reference, names = REVIEW[district]
        assert len(ars)==12 and ars.isdigit() and ags in names and ags not in checked
        assert service == ('L100042.LB.97514' if district=='09377' else 'L100022.LB.599-99107108017000')
        area, = [r for r in ba if r['kreis_ags'] == district]
        assert not area['split'] and area['traeger_nr']==number
        raw = (captures/sha256(url.encode()).hexdigest()).read_bytes()
        assert len(raw)==rec['size'] and sha256(raw).hexdigest()==rec['sha256']
        assert rec['received'].startswith(DAY+'T')
        eligible = {entry['id']:entry['title'].strip() for entry in json.loads(raw)
                    if entry.get('isPublicDisplayAllowed') is True and entry['role']['code']=='01'
                    and entry.get('criteria')==[]}
        assert set(eligible)=={old,target}
        checked[ags] = dict(ars=ars, place=names[ags], leika='99107108017000', service=service,
                            provider=number, old=old, office=target, title=eligible[target],
                            checked_by=reference, observed_at=rec['received'], sha256=rec['sha256'])
    assert set(checked)=={g for *_,entries in REVIEW.values()for g in entries}
    return dict(observed=DAY, supersedes='2026-06-10', routes=checked)

if __name__ == '__main__':
    if not __debug__: raise SystemExit('validation requires assertions')
    print(json.dumps(generate(Path(sys.argv[1])), indent=2, sort_keys=True, ensure_ascii=False))
