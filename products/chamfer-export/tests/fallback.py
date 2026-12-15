"""Read PDF output with the converter unavailable and the template missing."""
import argparse
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
from pypdf import PdfReader

def check(binary,directory):
    base={'template':'letter','format':'pdf','sender':['Clara Muster','Musterweg 4','12345 Musterstadt'],'recipient':['Sozialamt Musterstadt','Postfach 12345','12345 Musterstadt'],'date':'26.11.2026','subject':'Erstattung der Kosten','body':'Ich beantrage die Erstattung.','signature_name':'Clara Muster\nTim Muster','attachments':'Anlagen: Quittung, Bescheid'}
    results={}
    for name,mods in [('missing-converter',{}),('missing-template',{'template':'lawsuit','body':'\n\n'.join(f'Absatz {i}. Bitte prüfen Sie die beigelegten Unterlagen.' for i in range(200))})]:
        payload={**base,**mods}
        env={**os.environ,'SNTIQ_LIBREOFFICE':'/nonexistent/testing/converter'}
        if name=='missing-template':env['SNTIQ_DOCX_TEMPLATE']='/nonexistent/testing/template'
        with tempfile.TemporaryDirectory() as temp:
            path=Path(temp)/'out.pdf';subprocess.run([binary,'render','--output',path],input=json.dumps(payload).encode(),env=env,check=True)
            doc=PdfReader(path);body=' '.join(' '.join(p.extract_text().split())for p in doc.pages)
            for term in [*payload['recipient'],payload['subject'],'Quittung','Clara Muster','Tim Muster','Rechtsdienstleistungsgesetz','Chamfer',('Absatz 199.' if mods else payload['body'])]:
                assert term in body,term
            fontlist=subprocess.check_output(['pdffonts',path],text=True);assert 'DejaVuSans' in fontlist
            results[name]={'pages':len(doc.pages),'bytes':path.stat().st_size}
    if directory:(directory/'pdf-fallback.json').write_text(json.dumps(results,indent=2)+'\n')
    print(json.dumps(results))

if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--directory',type=Path);a=p.parse_args();check(a.binary.resolve(),a.directory)
