#!/usr/bin/env python3
"""Regenerate the reviewed June 2026 LSJV area directory from the official PDF.

    python3 gen/gen_youth_rlp.py /path/to/Jugendaemter_rlp.pdf > src/ingest/youth_rlp.json

A new edition needs a new review of the municipal exceptions and area codes.
Directory addresses are institutional contacts, not asserted filing locations.
"""
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

URL = "https://lsjv.rlp.de/fileadmin/lsjv/Themen/Kinder/Downloads/Landesjugendamt/Jugendaemter_rlp.pdf"
DIGEST = "0ca79862c208e52cf042320fcad1b2aace693583867c666403b5ac1b82fd3dd7"

# Kreis keys for the 24 counties, full municipality keys for the 12
# independent cities and the 5 towns with their own Jugendamt (§ 2 AGKJHG).
AREAS = {
    "Kreisverwaltung Ahrweiler": "07131",
    "Kreisverwaltung Altenkirchen": "07132",
    "Kreisverwaltung Alzey-Worms": "07331",
    "Stadtverwaltung Andernach": "07137003",
    "Kreisverwaltung Bad Dürkheim": "07332",
    "Kreisverwaltung Bad Kreuznach": "07133",
    "Stadtverwaltung Bad Kreuznach": "07133006",
    "Kreisverwaltung Bernkastel-Wittlich": "07231",
    "Kreisverwaltung Birkenfeld": "07134",
    "Kreisverwaltung Cochem-Zell": "07135",
    "Kreisverwaltung Donnersbergkreis": "07333",
    "Kreisverwaltung des Eifelkreises Bitburg-Prüm": "07232",
    "Stadtverwaltung Frankenthal": "07311000",
    "Kreisverwaltung Germersheim": "07334",
    "Stadtverwaltung Idar-Oberstein": "07134045",
    "Kreisverwaltung Kaiserslautern": "07335",
    "Stadtverwaltung Kaiserslautern": "07312000",
    "Stadtverwaltung Koblenz": "07111000",
    "Kreisverwaltung Kusel": "07336",
    "Stadtverwaltung Landau": "07313000",
    "Stadtverwaltung Ludwigshafen": "07314000",
    "Stadtverwaltung Mainz": "07315000",
    "Kreisverwaltung Mainz-Bingen": "07339",
    "Stadtverwaltung Mayen": "07137068",
    "Kreisverwaltung Mayen-Koblenz": "07137",
    "Kreisverwaltung Neuwied": "07138",
    "Stadtverwaltung Neuwied": "07138045",
    "Stadtverwaltung Neustadt": "07316000",
    "Stadtverwaltung Pirmasens": "07317000",
    "Kreisverwaltung Rhein-Hunsrück-Kreis": "07140",
    "Kreisverwaltung Rhein-Lahn-Kreis": "07141",
    "Kreisverwaltung Rhein-Pfalz-Kreis": "07338",
    "Stadtverwaltung Speyer": "07318000",
    "Kreisverwaltung Südliche Weinstraße": "07337",
    "Kreisverwaltung Südwestpfalz": "07340",
    "Stadtverwaltung Trier": "07211000",
    "Kreisverwaltung Trier-Saarburg": "07235",
    "Kreisverwaltung Vulkaneifel": "07233",
    "Kreisverwaltung Westerwaldkreis": "07143",
    "Stadtverwaltung Worms": "07319000",
    "Stadtverwaltung Zweibrücken": "07320000",
}


def extract(pdf: Path):
    if hashlib.sha256(pdf.read_bytes()).hexdigest() != DIGEST:
        raise ValueError("unreviewed or damaged LSJV PDF")
    text = subprocess.check_output(
        ["pdftotext", "-raw", "-enc", "UTF-8", str(pdf), "-"], text=True
    )
    records = {}
    for number, page in enumerate(text.split("\f"), start=1):
        lines = [line.strip() for line in page.splitlines() if line.strip()]
        for i, line in enumerate(lines):
            if not line.startswith(("Kreisverwaltung ", "Stadtverwaltung ")):
                continue
            j = next(j for j in (i + 1, i + 2) if "Jugendamt" in lines[j])
            title = " ".join(lines[i:j]).replace("Hunsrück- Kreis", "Hunsrück-Kreis")
            area = AREAS[title]
            k = next(k for k in (j + 2, j + 3) if re.fullmatch(r"\d{5} .+", lines[k]))
            plz, city = lines[k].split(" ", 1)
            if area in records or "@" in lines[k - 1]:
                raise ValueError(f"unrecognised block on page {number}: {title}")
            records[area] = dict(name=f"{title} - Jugendamt", street=lines[k - 1],
                                 plz=plz, city=city, page=number)
    if len(records) != 41 or set(records) != set(AREAS.values()):
        raise ValueError("incomplete LSJV directory")
    return dict(url=URL, sha256=DIGEST, edition="2026-06",
                reviewed_on="2026-12-21", entries=dict(sorted(records.items())))


if __name__ == "__main__":
    print(json.dumps(extract(Path(sys.argv[1])), ensure_ascii=False, indent=2))
