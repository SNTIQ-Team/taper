"""Compare the observable Taper place/court/card states with a frozen reference route."""
import argparse
import json
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect,sync_playwright

def snapshot(element):
    return element.evaluate("""root=>({
      text:root.innerText.replace(/\\s+/g,' ').trim(),
      links:[...root.querySelectorAll('a[href]')].map(a=>[a.textContent.trim(),a.getAttribute('href')]),
      fields:[...root.querySelectorAll('input,select')].map(e=>[e.id,e.value,e.getAttribute('aria-describedby')]),
      selected:[...root.querySelectorAll('button[aria-pressed=true]')].map(e=>e.textContent.trim())
    })""")

def run(browser,origin,lang,variant):
    context=browser.new_context(locale=lang,viewport={'width':args.width,'height':900},reduced_motion='reduce')
    context.route('**/*',lambda r:r.continue_() if urlsplit(r.request.url).hostname in (None,'localhost','127.0.0.1','::1') else r.abort())
    page=context.new_page()
    responses=[]
    page.on('response',lambda response:responses.append((urlsplit(response.url).path,response.status)))
    page.goto(origin+'/dt/taper',wait_until='load')
    deny=page.get_by_role('button',name={'de-DE':'Ablehnen','en-US':'Deny All'}[lang],exact=True)
    expect(deny).to_be_visible();deny.click();expect(deny).to_have_count(0)
    # Next in development inserts a debugger button into screenshots of the reference.
    if args.screens_dir:
        page.add_style_tag(content='nextjs-portal { display: none !important; }')
    module=page.locator('main [data-module=taper]')
    search=page.locator('#taper-place')
    states={}
    def check(label,element):
        states[label]=snapshot(element)
        if args.screens_dir:
            folder=args.screens_dir/(lang+'-'+str(args.width))
            folder.mkdir(parents=True,exist_ok=True)
            page.mouse.move(0,0)
            page.evaluate('document.fonts.ready')
            page.wait_for_timeout(220)
            element.screenshot(path=str(folder/(variant+'-'+label.replace(' ','-')+'.png')),animations='disabled')
    search.fill('Erding')
    match=page.locator('[data-taper-match]').first
    expect(match).to_be_visible(timeout=12000)
    check('name matches',module)
    match.click()
    court_tab=module.get_by_role('button',name={'en-US':'Courts','de-DE':'Gerichte'}[lang],exact=True)
    office=module.get_by_role('button',name='Landratsamt Erding',exact=False).first
    expect(office).to_be_visible(timeout=20000)
    page.wait_for_function("()=>!!document.querySelector('#taper-place') && !document.querySelector('[data-module=taper] [role=status]')")
    for _ in range(40):
        if sum(path.endswith('/resolve/authority') for path,_ in responses)>=7:break
        page.wait_for_timeout(100)
    assert sum(path.endswith('/resolve/authority') for path,_ in responses)>=7
    page.wait_for_timeout(75)
    check('competent offices',module)
    office.click()
    drawer=page.get_by_role('dialog')
    expect(drawer).to_contain_text('Landratsamt Erding');expect(drawer.locator('h4').first).to_be_visible()
    check('office and provenance',drawer)
    page.keyboard.press('Escape');expect(drawer).to_have_count(0)
    court_tab.click()
    postcode=page.locator('#taper-plz')
    check('court without confirmed postal code',module)
    postcode.fill('85435')
    matter=page.locator('#taper-matter')
    expect(matter.locator('option[value=zivil]')).to_have_count(1)
    matter.select_option('zivil')
    expect(module.locator('ol')).to_contain_text('Amtsgericht Erding')
    check('civil chain',module)
    matter.select_option('sozial')
    expect(module.locator('ol')).to_contain_text('Sozialgericht')
    check('social chain',module)
    postcode.fill('8543')
    expect(module.locator('ol')).to_have_count(0)
    check('invalidated chain',module)
    search.fill('München')
    expect(page.locator('[data-taper-match]').first).to_be_visible()
    check('new matches on existing place',module)
    search.press('Escape')
    expect(page.locator('[data-taper-match]')).to_have_count(0)
    context.close()
    return states

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--reference',required=True);p.add_argument('--candidate',required=True);p.add_argument('--output',type=Path,required=True)
p.add_argument('--screens-dir',type=Path)
p.add_argument('--width',type=int,default=1280)
args=p.parse_args()
assert all(urlsplit(url).hostname in ('localhost','127.0.0.1','::1') for url in (args.reference,args.candidate))
with sync_playwright() as pw:
    b=pw.chromium.launch(executable_path='/usr/bin/google-chrome-stable')
    receipt={}
    for lang in ('en-US','de-DE'):
        before=run(b,args.reference,lang,'reference');after=run(b,args.candidate,lang,'native')
        for key in before:
            assert before[key]==after[key],(lang,key,{field:(before[key][field],after[key][field]) for field in before[key] if before[key][field]!=after[key][field]})
        receipt[lang]=list(before)
    b.close()
args.output.write_text(json.dumps(receipt,indent=2)+'\n')
