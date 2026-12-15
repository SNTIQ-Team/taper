"""Compare native Taper's module, metadata and desktop/mobile layout with a local reference."""
import argparse,json
from pathlib import Path
from urllib.parse import urlsplit

import requests
from bs4 import BeautifulSoup
from PIL import Image,ImageChops
from playwright.sync_api import sync_playwright

parser=argparse.ArgumentParser(description=__doc__)
for key in ('reference','candidate','output'):parser.add_argument('--'+key,required=True)
args=parser.parse_args()
assert all(urlsplit(x).hostname in ('127.0.0.1','localhost','::1') for x in [args.reference,args.candidate])
out=Path(args.output)
out.mkdir(parents=True,exist_ok=True)
report={'locales':{},'views':[]}
for locale in ['en','de','ru','uk']:
    pages=[]
    for origin in [args.reference,args.candidate]:
        res=requests.get(origin+'/dt/taper',headers={'Accept-Language':locale,'User-Agent':'Twitterbot'},timeout=20)
        res.raise_for_status()
        pages.append(BeautifulSoup(res.content,'html5lib'))
    old,new=pages
    assert old.select_one('[data-module=taper]')==new.select_one('[data-module=taper]'),locale
    assert old.title.string==new.title.string
    for sel,attr in [('link[rel=canonical]','href'),('meta[name=description]','content')]:
        assert old.select_one(sel)[attr]==new.select_one(sel)[attr]
    assert [json.loads(x.string) for x in old.select('script[type="application/ld+json"]')]==[json.loads(x.string) for x in new.select('script[type="application/ld+json"]')],locale
    report['locales'][locale]=old.html.get('lang')
with sync_playwright() as playwright:
    browser=playwright.chromium.launch(executable_path='/usr/bin/google-chrome-stable')
    for width,height in [(1440,920),(390,844)]:
        images=[]
        dimensions=[]
        for name,origin in [('reference',args.reference),('native',args.candidate)]:
            page=browser.new_page(locale='de-DE',viewport={'width':width,'height':height},reduced_motion='reduce',device_scale_factor=1)
            page.route('**/*',lambda route:route.continue_() if urlsplit(route.request.url).hostname in (None,'127.0.0.1','localhost','::1') else route.abort())
            page.goto(origin+'/dt/taper',wait_until='load')
            cookie=page.locator('button[data-action=deny],button').filter(has_text='Ablehnen').first
            if cookie.is_visible():cookie.click()
            page.evaluate('document.fonts.ready')
            page.locator('#taper-place').focus()
            page.wait_for_timeout(350)
            module=page.locator('[data-module=taper]')
            screens=out/(name+'-'+str(width)+'.png')
            module.screenshot(path=str(screens),animations='disabled')
            images.append(Image.open(screens).convert('RGB'))
            dimensions.append({k:round(v,2) for k,v in module.bounding_box().items()})
            page.close()
        assert dimensions[0]==dimensions[1],dimensions
        delta=ImageChops.difference(*images)
        h=delta.histogram()
        diff=sum(h[i] for i in range(len(h)) if i%256>8)/(images[0].width*images[0].height*3)
        report['views'].append({'width':width,'module':dimensions[0],'channel_delta_over_8':diff})
    browser.close()
(out/'comparison.json').write_text(json.dumps(report,indent=2)+'\n')
print(json.dumps(report,indent=2))
