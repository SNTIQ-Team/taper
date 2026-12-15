"""Capture the translated, accessible graph controls from a local reference implementation."""
import argparse
import json
from pathlib import Path
from urllib.parse import urlsplit
from bs4 import BeautifulSoup, NavigableString
from playwright.sync_api import expect, sync_playwright

p=argparse.ArgumentParser(description=__doc__);p.add_argument('origin');args=p.parse_args()
assert urlsplit(args.origin).hostname in ('localhost','127.0.0.1','::1')
dest=Path(__file__).resolve().parents[1]/'assets'
translations=json.loads((dest/'i18n.json').read_bytes())['en']['taper']
with sync_playwright() as pw:
 browser=pw.chromium.launch(executable_path='/usr/bin/google-chrome-stable')
 page=browser.new_page(locale='en-US',reduced_motion='reduce')
 page.goto(args.origin+'/dt/taper');page.get_by_role('button',name='Deny All',exact=True).click()
 page.get_by_role('button',name=translations['germanyBtn']).click()
 canvas=page.locator('canvas')
 expect(canvas).to_be_visible()
 panel=canvas.locator('xpath=../..')
 expect(panel.get_by_role('status')).to_have_count(0,timeout=35000)
 markup=BeautifulSoup(panel.evaluate('e=>e.outerHTML'),'html.parser')
 browser.close()
keys=['germanySearch','relations.context','collapseAll','graphCanvasLabel','zoomIn','zoomOut','resetView','legendTitle','legend.nodes','legend.relations','legend.deAuthority','legend.deCourt','legend.euInstitution','legend.euCourt','legend.layoutHub','legend.focus','legend.structural','legend.appeal','legend.judicialReview','rel.supervision','legend.sectoral','legend.audit','legend.maladministration','legend.accountability','legend.coLegislation','rel.successor','germanyHint','euRelationsCaveat']
by_text={translations[k]:k for k in keys}
seen=set()
for el in markup.find_all(True):
 for attr in ('aria-label','title','placeholder'):
  t=el.get(attr)
  if t in by_text:
   key=by_text[t];el[attr]='{{'+key+'}}';seen.add(key)
 for text in list(el.children):
  if not isinstance(text,NavigableString) or str(text) not in by_text: continue
  key=by_text[str(text)];text.replace_with('{{'+key+'}}');seen.add(key)
assert seen==set(keys),(set(keys)-seen,seen-set(keys))
can=markup.canvas
for attr in ('height','width','style'):can.attrs.pop(attr,None)
buttons=markup.find_all('button')
assert len(buttons)==5,len(buttons)
for button,action in zip(buttons,['relations','collapse','zoomIn','zoomOut','resetView']):
 button['data-map-action']=action
markup.select_one('input').attrs.pop('value',None)
markup.select_one('input')['data-map-query']=''
can['data-map-canvas']=''
for parent,key in [(markup.select_one('input').parent,'results'),(can.parent,'notice'),(can.parent,'hover'),(markup.select('ul')[-1],'thread')]:
 child=markup.new_tag('template' if key=='thread' else 'span'); child['data-map-slot']=key
 if key!='thread':child['style']='display:contents'
 parent.append(child)
assert '{{' in str(markup) and '127.0.' not in str(markup)
(dest/'canvas-template.html').write_text(str(markup)+'\n')
