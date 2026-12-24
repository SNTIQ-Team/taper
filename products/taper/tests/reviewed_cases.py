"""Expected changes for the dated PVOG refresh. Keep the pre-refresh fixtures usable.

The strings below are the department titles checked against the archived
detail responses. Where PVOG supplies a short title, the administration is
included in Taper's display name. Check the external ID as well as that name.
"""
import json
import pathlib
import sqlite3


def has_refresh(path):
    with sqlite3.connect(pathlib.Path(path).resolve().as_uri() + "?mode=ro", uri=True) as db:
        row = db.execute("SELECT value FROM build_info WHERE key='snapshots'").fetchone()
    dates = json.loads(row[0])
    return all(dates.get(source) == "2026-12-23" for source in ("pvog-contacts", "pvog-relations"))


# The five unambiguous replacements below have a direct local match for
# LeiKa 99107029017000, with no second deciding local office for that service.
SINGLE = {
    "06-stadt-asylblg_grund", "07-stadt-asylblg_grund", "08-stadt-asylblg_grund",
    "08-kreis-asylblg_grund", "15-kreis-asylblg_grund",
}

CASES = {
    # Budget 2025, product 31300, page 426 and the Amt's current
    # responsibilities for Asylbewerberleistungen in Albersdorf.
    "01-kreis-asylblg_grund": ("L100012.OE.254485553", "Amt Mitteldithmarschen - Fachdienst 210 Ordnung und Soziales"),
    "01-stadt-asylblg_grund": ("L100012.OE.9029256", "Stadt Flensburg - Einwanderungsbüro - Immigration Office"),
    "03-kreis-asylblg_grund": ("L100040.OE.319575528", "Landkreis Gifhorn - Asylbewerberleistungsstelle"),
    "06-stadt-asylblg_grund": ("L100001.OE.397915915", "Stadt Darmstadt - Amt für Soziales und Prävention, "
        "Abteilung Unterbringungsmanagement und soziale Hilfen für Geflüchtete und Wohnungslose"),
    "07-stadt-asylblg_grund": ("L100039.OE.322403587", "Stadt Koblenz - Existenzsichernde Leistungen (Sozialamt)"),
    "08-stadt-asylblg_grund": ("L100022.OE.6058873", "Stadt Stuttgart - Amt für Soziales und Teilhabe, "
        "Abteilung Sozialleistungen, Leistungen nach dem Asylbewerberleistungsgesetz (AsylbLG)"),
    "08-kreis-asylblg_grund": ("L100022.OE.6042353", "Landratsamt Böblingen - Migration und Flüchtlinge"),
    "10-kreis-sgb12_kap4": ("L100010.OE.100082802", "Landkreis Merzig-Wadern - Amt für soziale Angelegenheiten"),
    "12-kreis-sgb12_kap4": ("L100041.OE.113039979", "Landkreis Barnim - Monetäre Hilfen"),
    "12-kreis-asylblg_grund": ("L100041.OE.113039980", "Landkreis Barnim - Ausländerbetreuung"),
    "15-kreis-sgb12_kap4": ("L100008.OE.18024796", "Altmarkkreis Salzwedel - Sachgebiet SGB XII Asylbewerberleistungsgesetz"),
    "16-stadt-sgb12_kap4": ("L100038.OE.207777233", "Landeshauptstadt Erfurt, Stadtverwaltung - "
        "Leistungen innerhalb SGB XII (Grundsicherung, HLU, Sinnesbehindertengeld etc.)"),
    "16-stadt-asylblg_grund": ("L100038.OE.207778320", "Landeshauptstadt Erfurt, Stadtverwaltung - Migration"),
    "16-kreis-sgb2_traeger": ("L100038.OE.550981", "Landratsamt Eichsfeld - Grundsicherungsamt - Jobcenter"),
    "16-kreis-sgb12_kap4": ("L100038.OE.409992", "Landratsamt Eichsfeld - Sozialamt"),
    "edge-zkt-kreis": ("L100001.OE.10240535", "Main-Kinzig-Kreis - Kommunales Center für Arbeit (KCA) Jobcenter - "
        "Anstalt des öffentlichen Rechts des Main-Kinzig-Kreises - Region Gelnhausen"),
    "edge-age-limit-zkt-kreis": ("L100001.OE.10090606", "Main-Kinzig-Kreis - Amt für soziale Teilhabe und Förderung - Existenzsicherung"),
}
for key in ("10-kreis", "12-kreis", "15-kreis", "16-stadt", "16-kreis"):
    CASES[key + "-sgb12_kap3_ortlich"] = CASES[key + "-sgb12_kap4"]
CASES["15-kreis-asylblg_grund"] = CASES["15-kreis-sgb12_kap4"]
CASES["edge-ukraine-title-zkt"] = CASES["edge-zkt-kreis"]

REGISTRIES = {
    "16071055": ("L100038.OE.764342", "Verwaltungsgemeinschaft Mellingen - Standesamt"),
    "16077003": ("L100038.OE.697255", "Stadtverwaltung Schmölln - Standesamt"),
}
