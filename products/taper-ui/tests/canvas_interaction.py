"""Compare desktop/phone map navigation and the map for the selected locality."""
import argparse,hashlib,json
from pathlib import Path
from urllib.parse import urlsplit
from io import BytesIO
from PIL import Image,ImageChops
from playwright.sync_api import expect,sync_playwright


def inspect(browser,origin,width):
    context=browser.new_context(locale='en-US',viewport={'width':width,'height':900},reduced_motion='reduce')
    page=context.new_page()
    context.route('**/*',lambda route:route.continue_() if urlsplit(route.request.url).hostname in (None,'127.0.0.1','localhost','::1') else route.abort())
    errors=[]; page.on('pageerror',lambda e:errors.append(str(e)))
    page.goto(origin+'/dt/taper');page.get_by_role('button',name='Deny All',exact=True).click()
    page.add_style_tag(content='nextjs-portal { display:none !important }')
    canvas=page.locator('canvas[aria-label]')
    panel=canvas.locator('xpath=../..')
    pictures={}
    def capture(label):
        expect(canvas).to_be_visible()
        expect(panel.get_by_role('status')).to_have_count(0,timeout=18000)
        page.mouse.move(0,0);page.wait_for_timeout(1150)
        pictures[label]=canvas.screenshot(animations='disabled')
    page.get_by_role('button',name='Open institutional domains').click()
    capture('before')
    def pointer(event,pointer_id,x,y):
        canvas.evaluate("""(c,p)=>{const r=c.getBoundingClientRect();
          c.dispatchEvent(new PointerEvent(p[0],{bubbles:true, pointerType:'touch',
            pointerId:p[1], clientX:r.left+p[2], clientY:r.top+p[3]}))
        }""",[event,pointer_id,x,y])
    # Exercise true native pointer capture with the browser mouse for the drag.
    canvas.scroll_into_view_if_needed();box=canvas.bounding_box()
    x,y=box['x']+80,box['y']+120
    page.mouse.move(x,y);page.mouse.down();page.mouse.move(x+63,y+29,steps=8);page.mouse.up()
    capture('drag')
    canvas.evaluate("""c=>c.dispatchEvent(new WheelEvent('wheel',{bubbles:true,cancelable:true,ctrlKey:true,deltaY:-100}))""")
    capture('ctrl-wheel')
    # Synthetic pointer events have no trusted capture id, so the test intercepts the
    # platform capture call while exercising the product's two-contact geometry.
    canvas.evaluate("c=>{c.setPointerCapture=()=>{}}")
    pointer('pointerdown',11,85,120);pointer('pointerdown',12,135,120)
    pointer('pointermove',12,155,120);pointer('pointermove',11,74,110)
    pointer('pointerup',12,155,120);pointer('pointerup',11,74,110)
    capture('two-finger-scale')
    panel.get_by_role('button',name='Reset view',exact=True).click();capture('reset')
    # Local workspace: the graph now has real competent offices and court links.
    page.get_by_role('button',name='Back',exact=True).click()
    search=page.locator('#taper-place');search.fill('Erding')
    page.locator('[data-taper-match]').first.click()
    page.get_by_role('button',name='Courts',exact=True).click()
    page.locator('#taper-plz').fill('85435')
    page.locator('#taper-matter').select_option('zivil')
    expect(page.locator('[data-module=taper] ol')).to_contain_text('Amtsgericht Erding')
    page.get_by_role('button',name='Graph',exact=True).click()
    capture('competent-local')
    assert not errors,errors
    context.close()
    return pictures


def main():
    p=argparse.ArgumentParser(description=__doc__)
    for key in ('reference','candidate'):p.add_argument('--'+key,required=True)
    p.add_argument('--output',type=Path,required=True)
    args=p.parse_args()
    assert all(urlsplit(o).hostname in ('localhost','127.0.0.1') for o in [args.reference,args.candidate])
    result=[]
    with sync_playwright() as pw:
        browser=pw.chromium.launch(executable_path='/usr/bin/google-chrome-stable')
        for width in (390,1280):
            left=inspect(browser,args.reference,width);right=inspect(browser,args.candidate,width)
            for state in left:
                a,b=[Image.open(BytesIO(img)).convert('RGB') for img in (left[state],right[state])]
                assert a.size==b.size
                bounds=ImageChops.difference(a,b).getbbox()
                result.append(dict(width=width,state=state,delta_bounds=bounds,reference_sha256=hashlib.sha256(left[state]).hexdigest(),native_sha256=hashlib.sha256(right[state]).hexdigest()))
                if bounds:
                    tmp=Path('/dev/shm/taper-gestures');tmp.mkdir(exist_ok=True)
                    (tmp/f'{width}-{state}-reference.png').write_bytes(left[state]);(tmp/f'{width}-{state}-native.png').write_bytes(right[state])
            args.output.write_text(json.dumps(result,indent=2)+'\n')
        browser.close()
    print(len(result),'gesture and local states;',sum(r['delta_bounds'] is None for r in result),'pixel-identical')

if __name__=='__main__':main()
