"""Search a foreign-language institution alias without attaching arbitrary localities."""
import argparse,json
from pathlib import Path
from urllib.parse import urlsplit
import requests
from playwright.sync_api import sync_playwright,expect

p=argparse.ArgumentParser(description=__doc__);p.add_argument('--base',required=True);p.add_argument('--output',required=True,type=Path)
args=p.parse_args()
assert urlsplit(args.base).hostname in ('localhost','127.0.0.1','::1')
def get(path,**query):
    reply=requests.get(args.base+'/taper/'+path,params=query,timeout=5)
    assert reply.status_code in (200,404), (path, reply.status_code)
    if reply.status_code==404: assert reply.json().get("status")=="not_found_in_searched_scope"
    return reply.json()
checks=[]
for term in ('омбудсмен','東京','🙂🙂','%','_'):
    for route,query,keys in [
        ('places',{'q':term},('matches','court_register_only')),
        ('resolve/place',{'q':term,'purpose':'authority'},('total',)),
        ('resolve/place',{'q':term,'purpose':'court'},('total',)),
        ('courts',{'q':term},('total',))
    ]:
        result=get(route,**query)
        for key in keys: assert result[key] in ([],0),(route,term,result[key])
        checks.append({'query':term,'route':route,'fields':{k:result[k] for k in keys}})
mixed=get('resolve/place',plz='85435',ort='東京',purpose='authority')
assert mixed['total']==0
valid=get('places',q='Erding')['matches'][0]
assert valid['name']=='Erding'
with sync_playwright() as pw:
    browser=pw.chromium.launch(executable_path='/usr/bin/google-chrome-stable')
    page=browser.new_page(locale='en-US')
    page.goto(args.base+'/dt/taper')
    page.get_by_role('button',name='Deny All',exact=True).click()
    page.get_by_role('button',name='Open institutional domains').click()
    field=page.get_by_role('textbox',name='Find an authority, EU institution or court')
    with page.expect_response(lambda res:urlsplit(res.url).path.endswith('/places') and res.request.method=='GET') as request:
        field.fill('омбудсмен')
    assert request.value.json()['matches']==[]
    alias=page.get_by_role('button',name='Europäische Bürgerbeauftragte')
    expect(alias).to_be_visible(timeout=20000)
    names=page.locator('[data-map-slot=results] button').all_inner_texts()
    assert len(names)==1 and 'Bürgerbeauftragte' in names[0],names
    alias.click();expect(field).to_have_value('')
    browser.close()
args.output.write_text(json.dumps({'http':checks,'name_plus_plz':mixed['total'],'control_locality':valid['name'],'visible_german_result_for_russian_query':names},ensure_ascii=False,indent=2)+'\n')
