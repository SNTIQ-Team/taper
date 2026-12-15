"""Run HTTP and JSON-RPC through the Rust executable and compare complete JSON to Taper's FastAPI routes."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import time
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
from urllib.parse import urlencode
import requests

def compare(source, database, binary, output):
    os.environ['TAPER_DB']=str(database)
    sys.path.insert(0,str(source))
    class Law(BaseHTTPRequestHandler):
        def do_GET(self):
            status,content_type,body,snap=200,'application/json',b'{"status":"ok","total":1}','snapshot-one'
            if self.path.startswith('/acts/'):
                content_type,body,snap='text/markdown','# § 1\nTest.'.encode(),'snapshot-two'
                if '/missing/' in self.path: status,content_type,body=404,'application/json',b'{"detail":"missing"}'
            self.send_response(status)
            self.send_header("content-type",content_type)
            self.send_header("x-kerf-snapshot",snap)
            self.send_header("Content-Length",len(body))
            self.end_headers()
            self.wfile.write(body)
        def log_message(self,*args):pass
    proxy=ThreadingHTTPServer(("127.0.0.1",0),Law)
    Thread(target=proxy.serve_forever,daemon=True).start()
    os.environ["KERF_RESEARCH_URL"]=f"http://127.0.0.1:{proxy.server_port}"
    def stable(value):
        if not isinstance(value,dict):return value
        value=dict(value)
        for key in ('observed_at','retrieved_at'):
            if key in value and isinstance(value[key],str):
                assert datetime.fromisoformat(value[key]).tzinfo is not None
                value[key]='<verified retrieval time>'
        return {k:stable(v) for k,v in value.items()}
    from fastapi.testclient import TestClient
    from api.main import app
    expected=TestClient(app)
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0)); port=sock.getsockname()[1]
    server=subprocess.Popen([binary,'--db',database,'serve','--port',str(port)],stdout=subprocess.DEVNULL)
    mcp=subprocess.Popen([binary,'--db',database,'stdio'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
    origin=f'http://127.0.0.1:{port}/taper'
    def rpc(n,method,params):
        message={'jsonrpc':'2.0','id':n,'method':method,'params':params}
        mcp.stdin.write(json.dumps(message)+'\n');mcp.stdin.flush()
        return json.loads(mcp.stdout.readline())['result']
    try:
        for _ in range(150):
            try:
                if requests.get(origin+'/health',timeout=.3).ok:break
            except requests.ConnectionError:time.sleep(.02)
        rpc(1,'initialize',{'protocolVersion':'2025-06-18','capabilities':{},'clientInfo':{'name':'parity','version':'1'}})
        catalog={t['name'] for t in rpc(2,'tools/list',{})['tools']}
        paths=[('health','/health',{}),('version','/version',{}),('stats','/stats',{}),('sources','/sources',{}),('matters','/matters',{})]
        for matter in ['sozial','zivil','asyl']:
            for sel in [{'plz':'12345'},{'plz':'12346'},{'ortk':'EXAMPLE-A','plz':'12345'},{'place_id':'place:jz:12345:EXAMPLE-B'}]:
                paths.append(('court_chain','/resolve/court',{'matter':matter,**sel}))
        for kind in ['jobcenter','sozialamt','standesamt','asylblg_behoerde']:
            for ags in ['99001001','99001002']:
                paths.append(('authority_resolution','/resolve/authority',{'kind':kind,'ags':ags}))
        for purpose in ['authority','court']:
            for args in [{'q':'München'},{'q':'80331 München'},{'q':'Neustad','limit':2},{'plz':'10115'},{'plz':'54636'},{'q':'Keinpassenderortxyz'},{'q':'012'},{'ags':'09162000'},{'q':'München','as_of':'2020-01-01'},{'q':'München','snapshot_id':'previous'},{'q':'München','limit':0}]:
                paths.append(('place_resolve','/resolve/place',{'purpose':purpose,**args}))
        for args in [{'q':'OLG München','limit':3},{'status':'dissolved','limit':8},{'level':'eu'},{'land':'02','offset':4,'limit':3},{'level':'xxx'},{'q':'ZZZZnotfound'}]:paths.append(('court_search','/courts',args))
        for args in [{'xjustiz':'A1000'},{'name':'BGH 9. Zivilsenat'},{'name':'FG München'},{'ecli':'ECLI:DE:BFH:2022:example'},{'ecli':'ECLI:DE:ABXXXX'},{'ecli':'abc'},{'authority_id':10},{'name':'LG Bonn','xjustiz':'A1000'}]:paths.append(('court_lookup','/courts/lookup',args))
        for args in [{'limit':6},{'limit':3,'offset':15},{'limit':3,'offset':10000}]:paths.append(('court_mapping','/courts/mapping',args))
        for args in [{'plz':'10115','matter':'zivil'},{'plz':'80331','matter':'sozial'},{'plz':'54636','matter':'zivil'},{'plz':'00000','matter':'zivil'},{'plz':'10115','ortk':'__missing','matter':'zivil'},{'place_id':'place:jz:10115:BERLIN','matter':'straf'},{'place_id':'place:ags:09162000','matter':'zivil'},{'plz':'123','matter':'zivil'},{'plz':'80331','matter':'unknown'},{'matter':'sozial'},{'plz':'80331'}]:paths.append(('court_chain','/resolve/court',args))
        for args in [{'ags':'09162000','kind':'jobcenter'},{'ags':'11000000','kind':'auslaenderbehoerde'},{'place_id':'place:ags:02000000','kind':'jobcenter'},{'ags':'01001000','kind':'wohngeldstelle'},{'ags':'00000000','kind':'jobcenter'},{'place_id':'place:jz:10115:BERLIN','kind':'jobcenter'},{'place_id':'place:ags:09162000','ags':'09162000','kind':'jobcenter'},{'kind':'amtsgericht','ags':'09162000'},{'kind':'x','ags':'09162000'},{'kind':'jobcenter'},{'ags':'09162000'}]:paths.append(('authority_resolution','/resolve/authority',args))
        for args in [{'place_id':'place:ags:09162000','kind':'jobcenter'},{'place_id':'place:jz:10115:BERLIN','matter':'zivil'},{'place_id':'place:jz:80331:MUENCHEN','matter':'sozial'},{'place_id':'place:ags:09162000','matter':'zivil'},{'place_id':'place:jz:80331:MUENCHEN','kind':'jobcenter'},{'place_id':'place:ags:09162000','matter':'zivil','kind':'jobcenter'},{'place_id':'abc'},{'place_id':'place:ags:09162000'}]:paths.append(('competence_resolve','/resolve/competence',args))
        # status-aware competence: benefit kinds, request facts, routing, errors
        for args in [{'ags':'09162000','kind':'sgb2_traeger'},{'ags':'06435014','kind':'sgb2_traeger'},{'ags':'11000000','kind':'sgb2_traeger'},
                     {'ags':'09162000','kind':'sgb2_traeger','age_limit_reached':'true'},{'ags':'09162000','kind':'sozialamt','benefit_chapter':'4'},
                     {'ags':'09162000','kind':'sozialamt','benefit_chapter':'7','facility':'stationaer'},{'ags':'09162000','kind':'sozialamt','status':'resident'},
                     {'ags':'09162000','kind':'asylblg_behoerde','status':'duldung'},{'ags':'09162000','kind':'asylblg_behoerde','status':'duldung','months_of_stay':'36','facility':'kommunale_unterkunft'},
                     {'ags':'09162000','kind':'asylblg_behoerde','status':'recognised','status_since':'2026-10-15','as_of':'2026-11-02','ewf':'true'},
                     {'ags':'09162000','kind':'asylblg_behoerde','status':'recognised','facility':'none'},{'ags':'05315000','kind':'asylblg_behoerde','facility':'land_aufnahme'},
                     {'ags':'08111000','kind':'asylblg_aufnahme'},{'ags':'11000000','kind':'asylblg_grund'},{'ags':'02000000','kind':'sgb12_kap4'},{'ags':'09162000','kind':'sgb12_ueberortlich'},
                     {'ags':'09162000','kind':'sgb12_kap4','as_of':'2020-01-01'},{'ags':'09162000','kind':'auslaenderbehoerde','as_of':'2026-01-01'},{'ags':'09162000','kind':'auslaenderbehoerde','status':'duldung'},
                     {'ags':'09162000','kind':'sgb2_traeger','status':'bogus','months_of_stay':'x1'},{'ags':'09162000','kind':'sgb2_traeger','status_since':'2026-12-01','as_of':'2026-11-01'},
                     {'ags':'00000000','kind':'sgb2_traeger','ewf':'true'},
                     {'ags':'11000000','kind':'sgb12_kap4','plz':'10178'},{'ags':'11000000','kind':'sgb12_kap4','plz':'10178','street':'Karl-Liebknecht-Str.','house_number':'8'},
                     {'ags':'02000000','kind':'sozialamt','benefit_chapter':'4','plz':'22767','street':'Alte Königstraße','house_number':'29'},{'ags':'11000000','kind':'wohngeldstelle','plz':'13353'},
                     {'ags':'09162000','kind':'sozialamt','benefit_chapter':'7'},{'ags':'05111000','kind':'sozialamt','benefit_chapter':'8'},{'ags':'01001000','kind':'asylblg_aufnahme'},
                     {'ags':'11000000','kind':'sgb12_kap4','plz':'1017'},{'ags':'06631009','kind':'wohngeldstelle'},{'ags':'09162000','kind':'sozialamt'},{'ags':'09162000','kind':'asylblg_behoerde'}]:
            paths.append(('authority_resolution','/resolve/authority',args))
        for args in [{'place_id':'place:ags:09162000','kind':'sozialamt','benefit_chapter':'3'},{'place_id':'place:jz:80331:MUENCHEN','matter':'sozial','as_of':'2026-01-01'},{'place_id':'place:jz:80331:MUENCHEN','matter':'sozial','ewf':'true'}]:
            paths.append(('competence_resolve','/resolve/competence',args))
        import sqlite3
        with sqlite3.connect(database) as conn:
            for table,col,name,path in [('court','court_id','court_detail','/courts/'),('authority','id','authority_detail','/authorities/')]:
                ids=[r[0] for r in conn.execute(f'SELECT {col} FROM {table} ORDER BY {col} LIMIT 6')] if conn.execute("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",(table,)).fetchone()[0] else []
                ids+=['court:de:X9999','court:eu:C','bad'] if name=='court_detail' else [99999999,'bad']
                paths.extend((name,path+str(identifier),{}) for identifier in ids)
        for q in ['803','80331','Berlin','Bad','Neustadt','rding','erdnig','Muenchn','Unterföhrng','ZZZZzzzz','']:
            paths.append(('search_places','/places',{'q':q,'limit':6}))
        paths.append(("graph","/graph",{"v":"5"}))
        paths.append(("capabilities","/capabilities",{}))
        for args in [{},{'q':'Bürgergeld'},{'q':'Bürgergeld','act_id':'fed_sgb_2'},{'act_id':'missing','at':'2020-01-01'},{'act_id':'fed_bgb','norm':'§ 2','at':'2020-01-01','known_at':'2026-11-25T00:00:00Z'},{'plz':'10115','matter':'zivil','ags':'09162000','kind':'jobcenter'},{'plz':'54636','matter':'zivil'},{'q':'steuer','at':'2020-01-01'},{'plz':'00000','matter':'unknown'},{'ags':'bad','kind':'x'},{'act_id':'../../secret'},{'q':' '},{'q':''},{'q':'x','limit':26},{'q':'x','unsupported':True}]:
            if args.get('unsupported'): args['unsupported']='true'
            paths.append(('research','/research',args))
        receipt=[]
        http=requests.Session()
        for i,(name,path,args) in enumerate(paths,5):
            a=expected.get(path,params=args);b=http.get(origin+path,params=args,timeout=15)
            wanted,actual=a.json(),b.json()
            if name=="research":wanted,actual=stable(wanted),stable(actual)
            if (a.status_code,wanted)!=(b.status_code,actual):
                miss={k:[str(wanted.get(k))[:220],str(actual.get(k))[:220]] for k in set(wanted)|set(actual) if wanted.get(k)!=actual.get(k)} if isinstance(wanted,dict) and isinstance(actual,dict) else 'body'
                raise AssertionError((path,args,a.status_code,b.status_code,miss))
            if name not in catalog:raise AssertionError(name+' missing from MCP tools/list')
            tool_args=dict(args)
            if name in ('court_detail','authority_detail'): tool_args['court_id' if name=='court_detail' else 'authority_id']=path.rsplit('/',1)[1]
            direct=rpc(i,'tools/call',{'name':name,'arguments':tool_args})
            tool_body=json.loads(direct['content'][0]['text'])
            assert (stable(tool_body) if name=="research" else tool_body)==wanted,(path,'stdio mismatch')
            receipt.append({'path':path,'query':args,'http':a.status_code,'sha256':hashlib.sha256(json.dumps(wanted,sort_keys=True,ensure_ascii=False,separators=(',',':')).encode()).hexdigest()})
        report={'source':subprocess.check_output(['git','-C',source,'rev-parse','HEAD'],text=True).strip(),'snapshot':expected.get('/version').json()['snapshot_id'],'matched_http_and_stdio':len(receipt),'cases':receipt}
        if output:output.write_text(json.dumps(report,indent=2,ensure_ascii=False)+'\n')
        print(report['snapshot'],len(receipt),'HTTP and MCP responses match')
    finally:
        proxy.shutdown();proxy.server_close();mcp.stdin.close();mcp.wait(5);server.terminate();server.wait(5)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ['source','database','binary']:parser.add_argument('--'+name,type=Path,required=True)
    parser.add_argument('--output',type=Path)
    a=parser.parse_args();compare(a.source.resolve(),a.database.resolve(),a.binary.resolve(),a.output)
