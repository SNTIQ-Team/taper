"""Exercise the ordinary Taper route, its WASM worker and its native Taper backend."""
import argparse
import json
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import expect, sync_playwright


def run(args):
    results=[]
    with sync_playwright() as playwright:
        for name,engine,options in [('Chromium', playwright.chromium,{'executable_path':'/usr/bin/google-chrome-stable'}),('Firefox',playwright.firefox,{}),('WebKit',playwright.webkit,{})]:
            browser=engine.launch(**options)
            context=browser.new_context(locale='en-US',viewport={'width':1440,'height':960})
            context.route('**/*', lambda r:r.continue_() if urlsplit(r.request.url).hostname in (None,'127.0.0.1','localhost') else r.abort())
            page=context.new_page()
            seen=[];errors=[]
            page.on('response',lambda r:seen.append((urlsplit(r.url).path,r.status)))
            page.on('pageerror',lambda e: errors.append(str(e)))
            page.goto(args.base+'/dt/taper',wait_until='load')
            consent=page.get_by_role('button',name='Deny All',exact=True)
            expect(consent).to_be_visible()
            consent.click()
            expect(consent).to_have_count(0)
            form=page.locator('#taper-place')
            form.fill('Erding')
            hit=page.locator('[data-taper-match]').first
            expect(hit).to_contain_text('Erding',timeout=30000)
            form.press('ArrowDown')
            expect(hit).to_be_focused()
            hit.press('Enter')
            heading=page.get_by_role('heading',name='Erding',exact=True)
            expect(heading).to_be_focused()
            first=page.get_by_role('button',name='Landratsamt Erding',exact=False).first
            expect(first).to_be_visible(timeout=20000)
            # Incoming authority replies replace the results; the selected place retains keyboard focus.
            page.wait_for_function("() => !document.querySelector('[data-module=taper] [role=status]')")
            expect(heading).to_be_focused()
            first.focus();first.press('Enter')
            panel=page.get_by_role('dialog')
            expect(panel).to_be_visible()
            expect(panel).to_contain_text('Erding')
            page.keyboard.press('Escape')
            expect(panel).to_have_count(0)
            expect(first).to_be_focused()
            page.get_by_role('button',name='Courts',exact=True).click()
            postcode=page.locator('#taper-plz')
            expect(postcode).to_have_value('')
            postcode.fill('85435')
            expect(page.locator('#taper-matter option[value=zivil]')).to_have_count(1)
            page.locator('#taper-matter').select_option('zivil')
            expect(page.locator('[data-module=taper] ol')).to_contain_text('Amtsgericht Erding',timeout=20000)
            if page.locator('[data-action=languages]').count():
                before=sum('/court-chain' in path for path,status in seen)
                page.evaluate("window.taperLangProbe = 'same-document'")
                page.locator('[data-action=languages]:visible').first.click()
                page.locator('[data-action=lang-de]:visible').click()
                expect(page.get_by_role('button',name='Gerichte',exact=True)).to_have_attribute('aria-pressed','true')
                expect(postcode).to_have_value('85435')
                expect(page.locator('#taper-matter')).to_have_value('zivil')
                expect(page.locator('[data-module=taper] ol')).to_contain_text('Amtsgericht Erding')
                assert page.evaluate("window.taperLangProbe")=='same-document'
                assert sum('/court-chain' in path for path,status in seen)==before
                page.locator('[data-action=languages]:visible').first.click()
                page.locator('[data-action=lang-en]:visible').click()
                expect(page.get_by_role('button',name='Courts',exact=True)).to_have_attribute('aria-pressed','true')
            postcode.fill('8543')
            expect(page.locator('[data-module=taper] ol')).to_have_count(0)
            page.goto(args.base+'/dt/taper',wait_until='load')
            page.get_by_role('button',name='Open institutional domains').click()
            canvas=page.locator('canvas[aria-label]')
            expect(canvas).to_be_visible()
            # Controls and search can work while the drawing surface is blank.
            # The green EU entry mark is part of the actual Canvas backing store.
            page.wait_for_function("""() => {
              const c=document.querySelector('canvas[aria-label]');
              const pixels=c.getContext('2d').getImageData(0,0,c.width,c.height).data;
              for(let i=0;i<pixels.length;i+=4){
                if(pixels[i+1]>pixels[i]+60 && pixels[i+1]>pixels[i+2]+25 && pixels[i+3]===255) return true;
              }
              return false;
            }""",timeout=20000)
            # The two domains ease apart over 34 animation frames. Wait until
            # the blue German ring reaches its target before pointing at it.
            page.wait_for_function("""() => {
              const c=document.querySelector('canvas[aria-label]'), scale=c.width/c.clientWidth;
              const zoom=Math.min(1.05,Math.max(.38,(c.clientWidth-104)/380));
              const x=Math.round((c.clientWidth/2+190*zoom+15*zoom)*scale);
              const y=Math.floor(c.height/2);
              const p=c.getContext('2d').getImageData(x-3,y-3,7,7).data;
              for(let i=0;i<p.length;i+=4)if(p[i+2]>p[i]+80 && p[i+2]>p[i+1]+40) return true;
              return false;
            }""",timeout=20000)
            box=canvas.bounding_box()
            zoom=min(1.05,max(.38,(box['width']-104)/380))
            canvas.hover(position={'x':box['width']/2+190*zoom,'y':box['height']/2})
            expect(canvas.locator('xpath=../..').get_by_text('Deutschland',exact=True)).to_be_visible(timeout=12000)
            page.mouse.move(0,0)
            graph_query=page.get_by_role('textbox',name='Find an authority, EU institution or court')
            expect(graph_query).to_be_visible()
            graph_query.fill('омбудсмен')
            alias_hit=page.get_by_role('button',name='Europäische Bürgerbeauftragte',exact=False).first
            expect(alias_hit).to_be_visible(timeout=30000)
            alias_hit.click()
            expect(graph_query).to_have_value('')
            page.get_by_role('button',name='Zoom in',exact=True).click()
            page.get_by_role('button',name='Reset view',exact=True).click()
            page.get_by_role('button',name='Hierarchy',exact=True).click()
            root=page.get_by_role('treeitem',name='Deutschland',exact=True)
            expect(root).to_be_visible(timeout=30000)
            root.focus();root.press('ArrowRight')
            expect(root).to_have_attribute('aria-expanded','true')
            root.press('ArrowRight');bund=page.get_by_role('treeitem',name='Bund',exact=True)
            expect(bund).to_be_focused()
            bund.press('ArrowLeft');expect(root).to_be_focused()
            root.press('End');eu=page.get_by_role('treeitem',name='Europäische Union',exact=True)
            expect(eu).to_be_focused()
            eu.press('ArrowRight');eu.press('ArrowRight')
            real=page.locator('[data-tree-id]:focus')
            if int(real.get_attribute('data-tree-id'))<0:
                real.press('ArrowRight');real.press('ArrowRight')
            authority=real.get_attribute('aria-label')
            assert int(real.get_attribute('data-tree-id'))>0,authority
            real.press('Enter')
            expect(panel).to_be_visible()
            expect(panel).to_contain_text(authority,timeout=20000)
            page.keyboard.press('Escape')
            expect(real).to_be_focused()
            wasm=[path for path,status in seen if status==200 and path.endswith('.wasm') and '/taper-' in path]
            assert wasm,seen
            assert any(p.endswith('/graph') and s==200 for p,s in seen)
            assert any('/authorities/' in p and s==200 for p,s in seen)
            assert not errors,errors
            results.append({'browser':name,'wasm':wasm[0],'court':'Amtsgericht Erding','register_desk':'Landratsamt Erding','keyboard_card':authority,'runtime_errors':errors,'taper_responses':sum(p.startswith('/taper/') for p,s in seen)})
            args.output.write_text(json.dumps(results,ensure_ascii=False,indent=2)+'\n')
            print(name,results[-1],flush=True)
            browser.close()


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base',required=True);parser.add_argument('--output',type=Path,required=True)
    run(parser.parse_args())
