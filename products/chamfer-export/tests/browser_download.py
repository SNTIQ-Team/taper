"""Download via Chamfer's actual TypeScript client and the shared Rust/Taper HTTP listener."""
import argparse
import io
import json
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import zipfile
from hashlib import sha256
import requests
from playwright.sync_api import sync_playwright
from pypdf import PdfReader


def main(web,database,binary,output):
    with tempfile.TemporaryDirectory(prefix='chamfer-export-browser-') as tmp, socket.socket() as sock:
        root=Path(tmp);sock.bind(('127.0.0.1',0));port=sock.getsockname()[1];sock.close()
        source=web/'apps/web/modules/chamfer/engine/pdf.ts'
        esbuild=web/'node_modules/.bin/esbuild'
        bundle=root/'download.js';subprocess.run([esbuild,source,'--bundle','--platform=browser','--format=iife','--global-name=Chamfer','--define:process.env.NEXT_PUBLIC_KERF_API_BASE_URL=""','--define:process.env.NEXT_PUBLIC_TAPER_API_BASE_URL=""',f'--define:process.env.NEXT_PUBLIC_CHAMFER_API_BASE_URL="http://127.0.0.1:{port}/chamfer"',f'--outfile={bundle}'],check=True,capture_output=True)
        service=subprocess.Popen([binary,'--db',database,'serve','--port',str(port)])
        try:
            for _ in range(100):
                try:
                    if requests.get(f'http://127.0.0.1:{port}/taper/health',timeout=.2).ok:break
                except requests.ConnectionError:time.sleep(.03)
            letter={'layout':'lawsuit','senderBlock':['Mara Muster','Musterweg 11','10115 Berlin'],'recipientBlock':['Musterbehörde','Postfach 1234','10115 Berlin'],'date':'26.11.2026','subject':'Antrag auf Erstattung','body':'Ich bitte um Prüfung der beigefügten Unterlagen.','signatureName':'Mara Muster'}
            with sync_playwright() as playwright:
                browser=playwright.chromium.launch(executable_path='/usr/bin/google-chrome-stable',args=['--no-sandbox'])
                page=browser.new_page(accept_downloads=True)
                page.on("pageerror",lambda e:print("page error",e,flush=True))
                page.on('console',lambda msg: print('browser',msg.type,msg.text,flush=True) if msg.type=='error' else None)
                page.on('requestfailed',lambda req:print('request failure',req.method,req.failure,flush=True))
                page.on('response',lambda res: print('letter status',res.status,flush=True) if res.url.endswith('/letter') else None)
                # Navigate to a real loopback document so Chrome sees the actual network address space.
                page.goto(f'http://127.0.0.1:{port}/taper/health')
                page.set_content('<button id="docx">Word</button><button id="pdf">PDF</button>')
                preflight=requests.options(f'http://127.0.0.1:{port}/chamfer/letter',headers={'Origin':'https://sntiq.com','Access-Control-Request-Method':'POST','Access-Control-Request-Headers':'Content-Type'})
                assert preflight.status_code==200 and preflight.headers['access-control-allow-origin']=='https://sntiq.com'
                page.add_script_tag(content=bundle.read_text())
                page.evaluate("""letter => { for (const format of ['docx','pdf']) document.getElementById(format).onclick=()=>Chamfer.downloadLetterPdf(letter,{format,filename:'muster'}); }""",letter)
                results={}
                for fmt in ['docx','pdf']:
                    with page.expect_download(timeout=70000) as download:page.locator('#'+fmt).click()
                    f=download.value;assert f.suggested_filename=='muster.'+fmt
                    dest=root/f.suggested_filename;f.save_as(dest);data=dest.read_bytes()
                    if fmt=='docx':
                        with zipfile.ZipFile(io.BytesIO(data))as z:assert b'Postfach 1234' in z.read('word/document.xml')
                    else:assert 'Postfach 1234' in ' '.join(p.extract_text()for p in PdfReader(io.BytesIO(data)).pages)
                    results[fmt]={'download_name':f.suggested_filename,'bytes':len(data),'sha256':sha256(data).hexdigest()}
                browser.close()
            if output:output.write_text(json.dumps(results,indent=2)+'\n')
            print(json.dumps(results))
        finally:service.terminate();service.wait(5)

if __name__=='__main__':
    p=argparse.ArgumentParser()
    for value in ('web','database','binary'):p.add_argument('--'+value,type=Path,required=True)
    p.add_argument('--output',type=Path)
    a=p.parse_args();main(a.web.resolve(),a.database.resolve(),a.binary.resolve(),a.output)
