"""Capture Taper's existing accessible entry markup and page-only CSS from a local reference build."""
import argparse
import json
import re
from pathlib import Path
from urllib.parse import urlsplit

import requests
from bs4 import BeautifulSoup

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('origin')
args=parser.parse_args()
assert urlsplit(args.origin).hostname in ('127.0.0.1','localhost','::1')
dest=Path(__file__).resolve().parents[2]/'site-ui/assets/taper'
dest.mkdir(parents=True,exist_ok=True)
def get(path,lang='en'):
    reply=requests.get(args.origin+path,headers={'Accept-Language':lang,'User-Agent':'Twitterbot'},timeout=20)
    reply.raise_for_status()
    return reply
def doc(path,lang):
    return BeautifulSoup(get(path,lang).content,'html5lib')
def styles(page):
    return {urlsplit(el['href']).path:el['href'] for el in page.select('link[rel=stylesheet]')}
shared=styles(doc('/legal','en'))
metadata={}
for key,lang in [('en','en'),('de','de'),('ru','ru'),('ua','uk')]:
    page=doc('/dt/taper',lang)
    module=page.select_one('main > [data-module=taper]')
    assert module and module.select_one('h1').get_text()=='Taper' and module.select_one('input#taper-place')
    assert not module.select('script,iframe')
    if key=='en':
        template=module
        slots=[
            ('nav','aria-label','breadcrumb'),
            ('p[class*="moduleBand_line"]',None,'lead'),
            ('label[for=taper-place]',None,'searchLabel'),
            ('input#taper-place','placeholder','searchPlaceholder'),
            ('button[type=submit]',None,'searchBtn'),
            ('form + p > span',None,'examples'),
            ('button.group > span > span:first-child',None,'germanyBtn'),
            ('button.group > span > span:last-child',None,'germanyDoor'),
        ]
        for sel,attr,slot in slots:
            el=template.select_one(sel)
            assert el is not None,sel
            token='{{'+slot+'}}'
            if attr: el[attr]=token
            else: el.contents[0].replace_with(token)
        (dest/'start.html').write_text(str(template)+'\n')
    metadata[key]={'title':page.title.get_text(),'description':page.select_one('meta[name=description]')['content'],
                   'url':page.select_one('link[rel=canonical]')['href'],'ld':json.loads(page.select('script[type="application/ld+json"]')[-1].string)}
(dest/'metadata.json').write_text(json.dumps(metadata,ensure_ascii=False,indent=2)+'\n')
css='\n'.join(get(href).text for name,href in styles(page).items() if name not in shared)
css=re.sub(r'/\*[\s\S]*?\*/','',css).strip()
assert 'moduleBand_' in css and 'taper_' in css
(dest/'page.css').write_text(css+'\n')
all_css=css+'\n'+(dest.parent/'site.css').read_text()
maps={}
for prefix in ['moduleBand','nightBand','taper']:
    maps[prefix]={name:full for full,name in re.findall(r'(\b'+prefix+r'_([A-Za-z][\w-]*?)__[A-Za-z0-9_-]+)',all_css)}
assert 'go' in maps['taper'] and 'band' in maps['nightBand'] and 'head' in maps['moduleBand']
(dest/'classes.json').write_text(json.dumps(maps,indent=2)+'\n')
