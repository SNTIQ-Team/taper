"""Compare accessible hierarchy states and pixels on live native and reference routes."""
import argparse
import hashlib
import json
from io import BytesIO
from pathlib import Path
from urllib.parse import urlsplit

from PIL import Image, ImageChops
from playwright.sync_api import expect, sync_playwright

LOCALES = {
    "en-US": ("Deny All", "Open institutional domains", "Hierarchy"),
    "de-DE": ("Ablehnen", "Institutionenräume öffnen", "Hierarchie"),
}


def collect(browser,address,language,width):
    context = browser.new_context(locale=language, viewport={"width":width,"height":900}, reduced_motion="reduce")
    context.route("**/*",lambda route: route.continue_() if urlsplit(route.request.url).hostname in (None,"localhost","127.0.0.1","::1") else route.abort())
    page=context.new_page()
    seen=[]
    page.on("response", lambda r: seen.append((urlsplit(r.url).path, r.status)))
    page.goto(address+"/dt/taper", wait_until="load")
    deny, graph, hierarchy = LOCALES[language]
    page.get_by_role("button",name=deny,exact=True).click()
    page.add_style_tag(content="nextjs-portal { display: none !important }")
    page.get_by_role("button",name=graph,exact=False).click()
    expect(page.locator("canvas")).to_be_visible()
    page.get_by_role("button",name=hierarchy,exact=True).click()
    root=page.get_by_role("treeitem",name="Deutschland",exact=True)
    tree=page.get_by_role("tree")
    expect(root).to_be_visible(timeout=30000)
    image_states={}
    def capture(state):
        page.evaluate("document.fonts.ready")
        page.mouse.move(0,0)
        page.wait_for_timeout(170)
        markup=tree.evaluate("""root => Array.from(root.querySelectorAll('button'), b=>[
          b.getAttribute('aria-label'),b.getAttribute('title'),b.getAttribute('data-tree-id'),
          b.getAttribute('aria-level'),b.getAttribute('aria-expanded'),b.getAttribute('aria-selected'),
          b.tabIndex,b.innerText.trim(),b===document.activeElement])""")
        image=tree.screenshot(animations='disabled')
        image_states[state]=(markup,image)
    capture("roots")
    root.focus();root.press("ArrowRight");expect(root).to_have_attribute("aria-expanded","true")
    capture("german-domains")
    root.press("ArrowRight")
    federal=page.get_by_role("treeitem",name="Bund",exact=True)
    expect(federal).to_be_focused()
    federal.press("ArrowRight");expect(federal).to_have_attribute("aria-expanded","true")
    capture("federal-authorities")
    federal.press("End")
    eu=page.get_by_role("treeitem",name="Europäische Union",exact=True)
    expect(eu).to_be_focused();eu.press("ArrowRight");expect(eu).to_have_attribute("aria-expanded","true")
    capture("eu-institutions")
    eu.press("ArrowRight");first=page.locator("[data-tree-id]:focus")
    if int(first.get_attribute("data-tree-id"))<0:
        first.press("ArrowRight");first.press("ArrowRight")
    agency=first.get_attribute("aria-label");first.press("Enter")
    expect(page.get_by_role("dialog")).to_contain_text(agency,timeout=15000)
    page.keyboard.press("Escape");expect(first).to_be_focused()
    capture("closed-card")
    successes=[p for p,s in seen if p.endswith("/graph") and s==200]
    assert len(successes)==1,successes
    context.close()
    return image_states


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for key in ("reference","candidate"):
        parser.add_argument("--"+key, required=True)
    parser.add_argument("--output",type=Path,required=True)
    args=parser.parse_args()
    assert all(urlsplit(url).hostname in ("127.0.0.1","localhost","::1") for url in (args.reference,args.candidate))
    receipt=[]
    with sync_playwright() as pw:
        browser=pw.chromium.launch(executable_path="/usr/bin/google-chrome-stable")
        for lang in LOCALES:
            for width in (390,1280):
                old=collect(browser,args.reference,lang,width)
                new=collect(browser,args.candidate,lang,width)
                for label in old:
                    before,left=old[label];after,right=new[label]
                    # The original keyboard outline exposed its single Tab stop.
                    # The Rust product additionally declares that row with aria-selected.
                    for row in after:
                        if row[2] is not None: assert row[5]==("true" if row[6]==0 else "false"),row
                    assert [r[:5]+r[6:] for r in before]==[r[:5]+r[6:] for r in after],(lang,width,label,"accessible rows differ")
                    a=Image.open(BytesIO(left)).convert("RGB");b=Image.open(BytesIO(right)).convert("RGB")
                    assert a.size==b.size,(lang,width,label,a.size,b.size)
                    diff=ImageChops.difference(a,b).getbbox()
                    receipt.append(dict(lang=lang,width=width,state=label,accessible_buttons=len(after),size=a.size,pixel_difference_bounds=diff,reference_sha256=hashlib.sha256(left).hexdigest(),native_sha256=hashlib.sha256(right).hexdigest()))
                    if diff:
                        Path('/dev/shm/taper-tree-comparison').mkdir(exist_ok=True)
                        for kind,blob in (('reference',left),('native',right)):
                            (Path('/dev/shm/taper-tree-comparison')/f'{lang}-{width}-{label}-{kind}.png').write_bytes(blob)
        browser.close()
    args.output.write_text(json.dumps(receipt,indent=2)+'\n')
    print(len(receipt),'hierarchy states;',sum(r['pixel_difference_bounds'] is None for r in receipt),'pixel-identical')
if __name__=="__main__":
    main()
