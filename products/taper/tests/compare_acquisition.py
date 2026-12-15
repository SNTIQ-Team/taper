"""Replay the original Python harvesters against the same immutable public-source responses."""
import argparse
import hashlib
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from urllib.parse import parse_qsl, urlsplit
from unittest.mock import patch

import requests


def request_key(url):
    u = urlsplit(url)
    return (u.netloc, u.path, tuple(sorted(parse_qsl(u.query))))


class Replay:
    def __init__(self, root):
        self.objects = root / 'objects'
        self.index = {
            request_key(r['url']): r
            for f in (root / 'requests').glob('*.json')
            for r in [json.loads(f.read_text())]
        }

    def get(self, url, params=None, **kwargs):
        url = requests.Request('GET', url, params=params).prepare().url
        record = self.index[request_key(url)]
        body = (self.objects / record['sha256']).read_bytes()
        assert hashlib.sha256(body).hexdigest() == record['sha256']
        r = requests.Response()
        r.url, r.status_code, r._content, r.encoding = url, record['status'], body, 'utf-8'
        return r


def records(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def compare(args):
    sys.path.insert(0, str(args.reference / 'pipeline'))
    import fetch_ba, fetch_bayernportal, fetch_destatis, fetch_justiz
    import fetch_openplz, fetch_pvog, fetch_xrepository

    data = args.artifacts
    http = Replay(data / 'raw')
    report = {}
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        for module, current, argv in [
            (fetch_ba, 'ba-current', []),
            (fetch_destatis, 'destatis-current', []),
            (fetch_openplz, 'openplz-hb', ['--land', '04']),
            (fetch_xrepository, 'xrepository', []),
        ]:
            out = root / current
            out.mkdir()
            with patch.object(module, 'Http', return_value=http), patch.object(module, 'snapshot_dir', return_value=out), patch.object(sys, 'argv', ['oracle', *argv]):
                assert module.main() == 0
            for f in out.glob('*.jsonl'):
                assert records(f) == records(data / current / f.name), (module.__name__, f.name)
                report[f'{current}/{f.name}'] = len(records(f))

        current = data / 'justiz-berlin'
        places = records(current / 'places.jsonl')
        place_map = {}
        for p in places:
            orig = http.get(fetch_justiz.BASE + '/orte', params={'plzort':p['plz'], 'filter':'gericht'}).json()
            expected = [dict(plz=e['plz'], ortk=e['ortk'], ort=e['ort'], plzm=e.get('plzm'), gebm=e.get('gebm'),
                             gs_key='|'.join(e.get(k) or '' for k in ['gsbl','gsregbez','gskreis','gsort']))
                        for e in orig if e['plz']==p['plz']]
            assert p in expected
            place_map[p['plz'], p['ortk']] = p
        chain_rows = records(current / 'pchains.jsonl')
        hints = []
        for row in chain_rows:
            p = place_map[row['plz'], row['ortk']]
            cards, notes = fetch_justiz.fetch_chain(http, p['plz'], p['ort'], row['matter'])
            assert row['cards']==cards, (p['plz'], row['matter'], cards, row['cards'])
            hints.extend(dict(plz=p['plz'],ortk=p['ortk'],matter=row['matter'],text=h) for h in notes)
        assert records(current/'hinweise.jsonl') == hints
        report['justiz-berlin'] = {'places':len(places),'chains':len(chain_rows),'cards':sum(len(c['cards']) for c in chain_rows)}

        current = data / 'bayern-passau'
        roots = fetch_bayernportal.fetch_roots(http)
        assert records(current/'roots.jsonl')==roots
        rid = '39220431386'
        name = next(r['name'] for r in roots if r['root_id']==rid)
        doc = fetch_bayernportal.soup_of(http,f'/dokumente/behoerde/{rid}/organigramm')
        units = fetch_bayernportal.parse_tree(doc,rid)
        for u in units:
            u.update(root_id=rid,root_name=name)
            if u['oe_id']:
                d=fetch_bayernportal.soup_of(http, "/dokumente/behoerde/"+u['oe_id'])
                if d is not None:
                    u.update(fetch_bayernportal.parse_detail(d))
        assert units==records(current/'units.jsonl'), (units,records(current/'units.jsonl'))
        report['bayern-passau']={'roots':len(roots),'units':len(units)}

        # FITKO replaced /v2/locations on 2026-11-24. The 12-digit ARS is
        # confirmed independently by Destatis before replaying the original
        # service, authority, assignment and contact calls against it.
        current = data / 'pvog-current'
        ags, postal='09779194','86720'
        official=next(r['ars'] for r in records(data/'destatis-current'/'gemeinden.jsonl') if r['ags']==ags)
        received=http.get(fetch_pvog.BASE+'/v3/locations',params={'q':postal}).json()
        assert set(r['ars'] for r in received)=={official}
        openplz=root/'geo'
        openplz.mkdir()
        (openplz/'municipalities.jsonl').write_text(json.dumps({'key':ags,'postalCode':postal})+'\n')
        (openplz/'localities.jsonl').write_text('')
        out = root / 'pvog-current'
        out.mkdir()
        with patch.object(fetch_pvog,'HttpPool',return_value=http), patch.object(fetch_pvog,'ars_for_plz',return_value=official), patch.object(fetch_pvog,'latest_snapshot',side_effect=lambda name:openplz if name=='openplz' else out), patch.object(sys,'argv',['oracle','--kinds','auslaenderbehoerde,buergeramt','--workers','1']):
            assert fetch_pvog.main()==0
        for f in out.glob('*.jsonl'):
            assert records(f)==records(current/f.name),f.name
            report[f'pvog-current/{f.name}']=len(records(f))
        fixed=data/'pvog-domestic'
        improved={r['kind']:r for r in records(fixed/'competences.jsonl')}
        ref={r['kind']:r for r in records(out/'competences.jsonl')}
        assert improved['auslaenderbehoerde']==ref['auslaenderbehoerde']
        assert ref['buergeramt']['oe_id']=='B100019.OE.102941041'
        office=improved['buergeramt']
        listing=http.get(fetch_pvog.BASE+'/v7/servicedescriptions/'+official,params={'q':'Personalausweis beantragen','size':10}).json()
        service=next(r for r in listing['serviceDescriptions']['content'] if '99008001012000' in r['leikakeys'])
        assert office['lb_id']==service['id'] and service['name']=='Personalausweis; Beantragung'
        authority=http.get(fetch_pvog.BASE+'/v2/organisationunits/titles',params={'ars':official,'lbId':service['id']}).json()
        assert len(authority)==1 and office['oe_id']==authority[0]['id']=='L100042.OE.54425'
        assert office['oe_title']==authority[0]['title']
        for row in records(fixed/'units.jsonl'):
            assert row['detail']==http.get(fetch_pvog.BASE+'/v5/organisationunits/detail',params={'q':row['oe_id']}).json()
        assert not records(fixed/'misses.jsonl')
        report['pvog-domestic']={'municipality':ags,'ars':official,'previous_authority':ref['buergeramt']['oe_id'],'corrected_authority':office,'verified_against_service':service['name'],'required_leika':'99008001012000'}
    args.receipt.write_text(json.dumps(report, ensure_ascii=False,indent=2)+'\n')
    print(json.dumps(report,ensure_ascii=False))


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for arg in ('reference','artifacts','receipt'):
        parser.add_argument('--'+arg,required=True,type=Path)
    compare(parser.parse_args())
