"""Exercise the mounted letter route with fictional letters and compare its Word and print layouts."""
import argparse
from hashlib import sha256
import io
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import zipfile
from docx import Document
from lxml import etree as ET
from PIL import Image,ImageChops,ImageStat
from pypdf import PdfReader
import requests

BASE={'template':'letter','sender':['Clara Beispiel','Musterweg 11','80331 München'],'recipient':['Amt für Beispiele','Eingangsstelle','Am Platz 8','10115 Berlin'],'date':'26.11.2026','subject':'Antrag auf Kostenerstattung','body':'Sehr geehrte Damen und Herren,\n\nIch beantrage die Erstattung der angeführten Kosten.\n\nDie Belege liegen bei.\n\nMit freundlichen Grüßen'}
CASES={'basic':BASE,'extended':{**BASE,'template':'lawsuit','fax_vorab':'089 000 123','info_lines':['Ihr Az.: SG-B 538/26','Ihr Schreiben: 12.11.2026'],'ort':'Berlin','signature_name':'Clara Beispiel\nRobin Muster','attachments':'Anlagen: Kopie, Nachweis','recipient':['Sozialgericht Musterstadt','Kammer 5','Geschäftsstelle','Musterstraße 9','12345 Musterstadt'],'subject':'Prüfung von § 24b EStG & <Anlage>','body':'\n\n'.join(f'Absatz {i}. Die Positionen und Beträge sind im beigefügten Verzeichnis im Einzelnen aufgeführt. Ich bitte um Prüfung und schriftliche Rückmeldung.' for i in range(1,65))},'handfill':{**BASE,'signature_name':'','recipient':['Musterstelle'],'sender':['Name ohne Adresse'],'info_lines':[]}}
W={'w':'http://schemas.openxmlformats.org/wordprocessingml/2006/main'}
def paragraphs(data):
    with zipfile.ZipFile(io.BytesIO(data))as z:
        document=ET.fromstring(z.read('word/document.xml'))
        paragraphs=[]
        for p in document.xpath('//w:p[parent::w:body or parent::w:tc]',namespaces=W):
            parts=[]
            for c in p.xpath('./w:r/*',namespaces=W):
                kind=ET.QName(c).localname
                if kind=='t':parts.append(c.text or '')
                if kind in ('br','cr'):parts.append('\n')
                if kind=='tab':parts.append('\t')
            paragraphs.append(''.join(parts))
        fonts={name:sha256(z.read(name)).hexdigest()for name in z.namelist()if name.startswith('word/fonts/')}
        return paragraphs,fonts

def convert(docx,dir):
    profile=(dir/'lo').resolve().as_uri()
    subprocess.run(['soffice',f'-env:UserInstallation={profile}','--headless','--nologo','--convert-to','pdf:writer_pdf_Export','--outdir',dir,docx],capture_output=True,timeout=45,check=True)
    return (dir/(docx.stem+'.pdf')).read_bytes()
def raster(pdf,stem):
    subprocess.run(['/usr/bin/pdftoppm','-scale-to','1000','-png',pdf,stem],capture_output=True,check=True,timeout=30)
    return sorted(stem.parent.glob(stem.name+'-*.png'))
def compare(source,binary,directory):
    directory.mkdir(parents=True,exist_ok=True)
    sys.path.insert(0,str(source))
    from api.docx_render import render_docx,_add_marks
    with socket.socket()as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
    server=subprocess.Popen([binary,'serve','--port',str(port)])
    url=f'http://127.0.0.1:{port}/chamfer/letter'
    try:
        for _ in range(100):
            try:
                if requests.get(url,timeout=.3).status_code==405:break
            except requests.ConnectionError:time.sleep(.02)
        output={}
        for case,p in CASES.items():
            dest=directory/case;dest.mkdir(exist_ok=True)
            original=render_docx(**{k:p.get(k,[] if k=='info_lines' else None) for k in ('sender','recipient','ort','date','fax_vorab','info_lines','subject','body','signature_name','attachments')})
            ans=requests.post(url,json={**p,'format':'docx'},timeout=35)
            ans.raise_for_status();assert ans.headers['cache-control']=='no-store' and f'chamfer-{p["template"]}.docx' in ans.headers['content-disposition']
            ref,rd=paragraphs(original),paragraphs(ans.content)
            if ref!=rd:
                import difflib
                print('\n'.join(difflib.unified_diff(ref[0],rd[0],fromfile='original',tofile='rust')))
                raise AssertionError('Word body or embedded fonts differ')
            doc=dest/'reference.docx';doc.write_bytes(original)
            raw=convert(doc,dest);refpdf=_add_marks(raw);r=dest/'reference.pdf';r.write_bytes(refpdf)
            second=requests.post(url,json={**p,'format':'pdf'},timeout=65);second.raise_for_status();assert f'chamfer-{p["template"]}.pdf' in second.headers['content-disposition']
            n=dest/'native.pdf';n.write_bytes(second.content)
            expected,actual=PdfReader(r),PdfReader(n)
            assert len(expected.pages)==len(actual.pages),(case,len(expected.pages),len(actual.pages))
            for a,b in zip(expected.pages,actual.pages):
                assert ' '.join(a.extract_text().split())==' '.join(b.extract_text().split()),case
            imagesA,imagesB=raster(r,dest/'reference'),raster(n,dest/'native');means=[]
            for a,b in zip(imagesA,imagesB):
                with Image.open(a)as im1,Image.open(b)as im2:
                    diff=ImageChops.difference(im1.convert('L'),im2.convert('L'));means.append(round(ImageStat.Stat(diff).mean[0],6))
            output[case]={'image_mean_absolute_difference_0_to_255':means,'paragraphs':len(ref[0]),'embedded_fonts':len(ref[1]),'pages':len(expected.pages),'docx_sha256':sha256(ans.content).hexdigest(),'pdf_sha256':sha256(second.content).hexdigest()}
        (directory/'receipt.json').write_text(json.dumps(output,indent=2)+'\n');print(json.dumps(output),flush=True)
    finally:server.terminate();server.wait(5)
if __name__=='__main__':
    parser=argparse.ArgumentParser()
    for arg in ['source','binary','directory']:parser.add_argument('--'+arg,type=Path,required=True)
    a=parser.parse_args();compare(a.source.resolve(),a.binary.resolve(),a.directory.resolve())
