"""Build the same source planes twice and compare every SQLite field in primary-key order."""
import argparse
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory


def table_digest(db, table):
    columns = db.execute(f"PRAGMA table_info({table})").fetchall()
    order = [v[1] for v in sorted((v for v in columns if v[5]),key=lambda v:v[5])]
    keys = ",".join(order) if order else "rowid"
    hasher = hashlib.sha256()
    count = 0
    for row in db.execute(f'SELECT * FROM {table} ORDER BY {keys}'):
        hasher.update(json.dumps(row,ensure_ascii=False,separators=(',',':')).encode()+b'\n')
        count += 1
    return {'rows':count,'sha256':hasher.hexdigest()}


def compare(source,snapshots,binary,receipt):
    sys.path.insert(0,str(source/'pipeline'))
    import build_db as original
    def latest(name):
        family=snapshots/name
        return max((p for p in family.iterdir() if p.is_dir()), default=None) if family.is_dir() else None
    original.latest_snapshot=latest
    original.now=lambda: "2026-11-26T12:00:00+00:00"
    with TemporaryDirectory(prefix='taper-build-comparison-') as directory:
        directory=Path(directory)
        ref_path=directory/'reference.sqlite'
        new_path=directory/'candidate.sqlite'
        process=subprocess.Popen([binary,'--db',new_path,'build-sources','--snapshots',snapshots,'--built-at',original.now()],stdout=subprocess.PIPE,text=True)
        try:
            with sqlite3.connect(ref_path) as ref:
                ref.executescript((source/'db/schema.sql').read_text())
                original.load_geo(ref,latest('openplz'))
                if latest('justiz'): original.load_justiz(ref, latest('justiz'))
                if latest("pvog"):original.load_pvog(ref,latest("pvog"))
                if latest("ba"):original.load_ba(ref,latest("ba"))
                if latest("bayernportal"):original.load_bayernportal(ref,latest("bayernportal"))
                eu_day=original.load_eu_overlay(ref)
                original.apply_overrides(ref)
                original.drop_self_loops(ref)
                original.classify_landratsamt_roots(ref)
                original.load_courts(ref, latest('xrepository'))
                original.load_assignment_evidence(ref)
                dates={k:latest(k).name for k in ['openplz','justiz','pvog','ba','bayernportal'] if latest(k)}
                dates['eu_curated']=eu_day
                if latest('xrepository'):dates['xrepository']=latest('xrepository').name
                ref.executemany('INSERT INTO build_info VALUES (?,?)',[('schema_version','2'),('built_at',original.now()),('snapshots',json.dumps(dates))])
                assert original.validate.check(ref)==[]
            out=process.communicate(timeout=300)[0]
            if process.returncode:raise ValueError('Rust source build failed')
            meta=json.loads(out)
            with sqlite3.connect(ref_path) as ref,sqlite3.connect(new_path) as new:
                names=['land','kreis','gemeinde','gemeinde_plz','jz_place','matter','authority','authority_kind','competence','authority_external_id','court_chain','authority_edge','source_trust','caveat','court','court_alias','court_authority','assignment_evidence','build_info']
                data={}
                for table in names:
                    a,b=table_digest(ref,table),table_digest(new,table)
                    if a!=b:
                        raise AssertionError((table,a,b))
                    data[table]=b
                for term in ['Erding','Berlin','Muenchen','Saarland']:
                    sql="SELECT rowid FROM place_fts WHERE place_fts MATCH ? ORDER BY rowid"
                    assert ref.execute(sql,(term,)).fetchall()==new.execute(sql,(term,)).fetchall()
            total=sum(v['rows'] for v in data.values())
            archive={'source_commit':subprocess.check_output(['git','-C',source,'rev-parse','HEAD'],text=True).strip(),'sources':meta['sources'],'tables':data,'total_compared_rows':total}
            if receipt:receipt.write_text(json.dumps(archive,ensure_ascii=False,indent=2)+'\n')
            print(f'{len(data)} tables, {total} complete rows matched',flush=True)
        finally:
            if process.poll() is None:process.kill();process.wait()

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for key in ['source','snapshots','binary']:p.add_argument('--'+key,type=Path,required=True)
    p.add_argument('--receipt',type=Path)
    a=p.parse_args();compare(a.source.resolve(),a.snapshots.resolve(),a.binary.resolve(),a.receipt)
