"""Check Canvas pixels and sketch controls against the ordinary browser reference."""
import argparse
from io import BytesIO
import hashlib,json
from pathlib import Path
from urllib.parse import urlsplit
from PIL import Image,ImageChops
from playwright.sync_api import expect,sync_playwright

def collect(browser,origin,width,labels,variant,out):
    context=browser.new_context(locale=labels['locale'],viewport={'width':width,'height':900},reduced_motion='reduce')
    context.route('**/*',lambda route: route.continue_() if urlsplit(route.request.url).hostname in (None,'127.0.0.1','localhost','::1') else route.abort())
    page=context.new_page()
    page.goto(origin+'/dt/taper',wait_until='load')
    page.get_by_role('button',name=labels['deny'],exact=True).click()
    page.add_style_tag(content='nextjs-portal { display:none !important }')
    page.get_by_role('button',name=labels['open']).click()
    canvas=page.locator('canvas')
    panel=canvas.locator('xpath=../..')
    expect(canvas).to_be_visible()
    expect(panel.get_by_role('status')).to_have_count(0,timeout=25000)
    page.evaluate('document.fonts.ready')
    data={}
    def capture(name):
        page.wait_for_timeout(1300)
        rect=canvas.bounding_box()
        assert rect and rect['height']>=300
        info=panel.evaluate("""p=>({text:p.innerText.replace(/\\s+/g,' ').trim(),buttons:[...p.querySelectorAll('button')].map(b=>[b.textContent.trim(),b.getAttribute('aria-label'),b.getAttribute('aria-pressed'),b.title]),input:p.querySelector('input').value,canvas:[p.querySelector('canvas').width,p.querySelector('canvas').height,p.querySelector('canvas').getAttribute('aria-label')]})""")
        # Compare both Canvas drawing and surrounding controls. CSS animations are disabled by the fixture.
        for title,element in [('canvas',canvas),('controls',panel)]:
            path=out/f'{labels["locale"]}-{width}-{name}-{variant}-{title}.png'
            element.screenshot(path=str(path),animations='disabled')
        data[name]=info
    page.mouse.move(0,0)
    capture('overview')
    rect=canvas.bounding_box()
    zoom=min(1.05,max(.38,(rect['width']-104)/380))
    x=rect['x']+rect['width']/2+190*zoom;y=rect['y']+rect['height']/2
    canvas.hover(position={'x':x-rect['x'],'y':y-rect['y']})
    expect(panel.locator('p').filter(has_text='Deutschland').first).to_be_visible()
    capture('hover-germany')
    canvas.click(position={'x':x-rect['x'],'y':y-rect['y']})
    page.mouse.move(0,0)
    capture('german-branches')
    panel.get_by_role('button',name=labels['zoom'],exact=True).click()
    page.mouse.move(0,0);capture('zoom')
    panel.get_by_role('button',name=labels['relations'],exact=True).click()
    page.mouse.move(0,0);capture('all-relations')
    field=panel.get_by_role('textbox')
    field.fill('омбудсмен')
    result=panel.get_by_role('button',name='Europäische Bürgerbeauftragte')
    expect(result).to_be_visible()
    capture('eu-alias')
    result.click()
    expect(field).to_have_value('')
    page.mouse.move(0,0);capture('eu-authority')
    panel.get_by_role('button',name=labels['collapse'],exact=True).click()
    panel.get_by_role('button',name=labels['reset'],exact=True).click()
    page.mouse.move(0,0);capture('reset')
    context.close()
    return data

def main():
    p=argparse.ArgumentParser(description=__doc__)
    for name in ('candidate','reference'):p.add_argument('--'+name,required=True)
    p.add_argument('--screens-dir',type=Path,required=True);p.add_argument('--output',type=Path,required=True)
    a=p.parse_args()
    assert all(urlsplit(o).hostname in ('127.0.0.1','localhost') for o in [a.reference,a.candidate])
    langs={'en-US':'Deny All','de-DE':'Ablehnen'}
    copy=json.loads((Path(__file__).resolve().parents[1]/'assets/i18n.json').read_text())
    report=[]
    a.screens_dir.mkdir(parents=True,exist_ok=True)
    with sync_playwright() as pw:
        browser=pw.chromium.launch(executable_path='/usr/bin/google-chrome-stable')
        for lang,deny in langs.items():
            L=copy[lang[:2]]['taper']
            labels=dict(locale=lang,deny=deny,open=L['germanyBtn'],zoom=L['zoomIn'],reset=L['resetView'],collapse=L['collapseAll'],relations=L['relations.context'])
            for width in (390,1280):
                before=collect(browser,a.reference,width,labels,'original',a.screens_dir)
                after=collect(browser,a.candidate,width,labels,'native',a.screens_dir)
                for state in before:
                    if before[state]!=after[state]:
                        print('DOM difference',lang,width,state,{k:(before[state][k],after[state][k]) for k in before[state] if before[state][k]!=after[state][k]},flush=True)
                    for area in ('controls','canvas'):
                        files=[a.screens_dir/f'{lang}-{width}-{state}-{v}-{area}.png' for v in ('original','native')]
                        x,y=[Image.open(f).convert('RGB') for f in files]
                        bbox=None;delta=None
                        if x.size==y.size:
                            diff=ImageChops.difference(x,y);bbox=diff.getbbox()
                            r,g,b=diff.split();mx=ImageChops.lighter(r,ImageChops.lighter(g,b));delta=sum(mx.histogram()[9:])/(x.width*x.height)
                        report.append(dict(lang=lang,width=width,state=state,area=area,dom=before[state]==after[state],reference_size=x.size,native_size=y.size,bbox=bbox,pixel_delta_over_8=delta,hashes=[hashlib.sha256(f.read_bytes()).hexdigest() for f in files]))
                a.output.write_text(json.dumps(report,indent=2)+'\n')
                print(lang,width,len(report),flush=True)
        browser.close()

if __name__=='__main__':
    main()
