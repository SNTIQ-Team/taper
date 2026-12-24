"""Side-by-side check of two api.sntiq.com origins (the Python FastAPI service and the Rust
`sntiq-taper serve`) over the whole route inventory of the public API host.

usage: compare_platform.py --expected http://127.0.0.1:8001 --actual http://127.0.0.1:8011
                           [--cases benefit_cases.json] [--output receipt.json]

Every case sends the same raw request to both origins and compares
  - the status code;
  - the headers a client can act on (content-type, cache-control, location, allow,
    content-disposition, access-control-*, etag, last-modified, vary without the
    Accept-Encoding token that only Python's GZip middleware adds);
  - the body by representation: JSON as values (retrieval and observation times replaced by
    a checked placeholder), HTML/CSS/JS/SVG/fonts/text byte for byte.
Standard library only.
"""
import argparse
import hashlib
import http.client
import json
import re
import sys
import time
from datetime import datetime
from urllib.parse import urlencode, urlsplit

HEADERS = ["content-type", "cache-control", "location", "allow", "content-disposition",
           "access-control-allow-origin", "access-control-allow-methods",
           "access-control-allow-headers", "access-control-max-age", "etag", "last-modified"]
TIMES = ("observed_at", "retrieved_at")


def request(origin, method, path, headers=None, body=None):
    u = urlsplit(origin)
    conn = http.client.HTTPConnection(u.hostname, u.port, timeout=90)
    try:
        conn.request(method, path, body=body, headers=headers or {})
        r = conn.getresponse()
        data = r.read()
        return r.status, {k.lower(): v for k, v in r.getheaders()}, data
    finally:
        conn.close()


def stable(value):
    if isinstance(value, dict):
        out = {}
        for k, v in value.items():
            if k in TIMES and isinstance(v, str) and "T" in v:
                # a retrieval/observation instant of this request (research), not a register date
                assert datetime.fromisoformat(v.replace("Z", "+00:00")).tzinfo is not None, (k, v)
                v = "<checked time>"
            out[k] = stable(v)
        return out
    if isinstance(value, list):
        return [stable(v) for v in value]
    return value


def vary(value):
    return sorted(t.strip().lower() for t in (value or "").split(",") if t.strip() and t.strip().lower() != "accept-encoding")


W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"


def body_view(ctype, data):
    ctype = (ctype or "").split(";")[0].strip()
    if ctype == "application/json":
        try:
            return "json", stable(json.loads(data))
        except ValueError:
            return "bytes", hashlib.sha256(data).hexdigest()
    return "bytes", hashlib.sha256(data).hexdigest()


def first_difference(a, b, path="$"):
    if type(a) is not type(b):
        return f"{path}: {str(a)[:160]} != {str(b)[:160]}"
    if isinstance(a, dict):
        for k in sorted(set(a) | set(b), key=str):
            if k not in a or k not in b:
                return f"{path}.{k}: only in {'expected' if k in a else 'actual'}: {str(a.get(k, b.get(k)))[:160]}"
            d = first_difference(a[k], b[k], f"{path}.{k}")
            if d:
                return d
        return None
    if isinstance(a, list):
        if len(a) != len(b):
            return f"{path}: length {len(a)} != {len(b)}"
        for i, (x, y) in enumerate(zip(a, b)):
            d = first_difference(x, y, f"{path}[{i}]")
            if d:
                return d
        return None
    return None if a == b else f"{path}: {str(a)[:200]} != {str(b)[:200]}"


def sorted_lists(value):
    if isinstance(value, dict):
        return {k: sorted_lists(v) for k, v in value.items()}
    if isinstance(value, list):
        return sorted((sorted_lists(v) for v in value), key=lambda v: json.dumps(v, sort_keys=True, ensure_ascii=False))
    return value


def classify(path, status, kinds, views):
    """Name the known class of a difference; 'unexplained' otherwise (never counted as equal)."""
    (k1, k2), (v1, v2) = kinds, views
    if k1 == k2 == "json" and status[0] == status[1] and sorted_lists(v1) == sorted_lists(v2):
        return "order_only"
    if any(r in path for r in ("/resolve/court?", "/resolve/competence?", "/research?")) and k1 == k2 == "json":
        # the same chain in another order; the chain's register evidence names its first row
        def chain(v):
            v = v.get("components", {}).get("court", {}).get("data", v) if isinstance(v, dict) else v
            return sorted(json.dumps(c, sort_keys=True, ensure_ascii=False) for c in (v.get("chain") or []))
        if chain(v1) and chain(v1) == chain(v2) and [c["role"] for c in (v2.get("chain") or v2["components"]["court"]["data"]["chain"])][0] == "court":
            return "court_chain_order"
    if path.startswith("/taper/places?") and status == [200, 200]:
        return "places_name_search"
    return "unexplained"


def taper_cases(benefit_cases):
    q = lambda path, args=None: ("GET", "/taper" + path + ("?" + urlencode(args) if args else ""), {}, None)  # noqa: E731
    out = [q(p) for p in ["/health", "/version", "/stats", "/sources", "/matters", "/capabilities"]]
    out.append(q("/graph", {"v": "5"}))
    out.append(q("/graph"))
    out.append(q("/graph", {"v": "x" * 17}))
    # place search: Chamfer (limit 10), the graph viewer (limit 4), the earlier parity set
    for term in ["803", "80331", "85435", "Berlin", "Bad", "Neustadt", "rding", "erdnig", "Muenchn", "Unterföhrng",
                 "ZZZZzzzz", "München", "Erding", "Burg (Mosel)", "Frankfurt am Main", "Halle (Saale)", "Köln",
                 "10115", "Offenbach", "  ", "東京", "%", "Neustadt, Weinstr"]:
        out.append(q("/places", {"q": term, "limit": 10}))
    for term in ["Mün", "Ham", "Erding"]:
        out.append(q("/places", {"q": term, "limit": 4}))
    out += [q("/places", {"q": ""}), q("/places", {"q": "x" * 201}), q("/places", {"q": "Berlin", "limit": 0}),
            q("/places", {"q": "Berlin", "limit": 101}), q("/places", {"q": "Berlin", "limit": "x"}), q("/places"),
            q("/places", {"q": "Berlin", "as_of": "2020-01-01"})]
    for purpose in ["authority", "court"]:
        for args in [{"q": "München"}, {"q": "80331 München"}, {"q": "Neustad", "limit": 2}, {"plz": "10115"}, {"plz": "54636"},
                     {"q": "Keinpassenderortxyz"}, {"q": "012"}, {"ags": "09162000"}, {"q": "München", "as_of": "2020-01-01"},
                     {"q": "München", "snapshot_id": "previous"}, {"q": "München", "limit": 0}]:
            out.append(q("/resolve/place", {"purpose": purpose, **args}))
    for args in [{"q": "OLG München", "limit": 3}, {"status": "dissolved", "limit": 8}, {"level": "eu"},
                 {"land": "02", "offset": 4, "limit": 3}, {"level": "xxx"}, {"q": "ZZZZnotfound"}, {"q": "Amtsgericht Erding"}]:
        out.append(q("/courts", args))
    for args in [{"xjustiz": "A1000"}, {"name": "BGH 9. Zivilsenat"}, {"name": "FG München"}, {"ecli": "ECLI:DE:BFH:2022:example"},
                 {"ecli": "ECLI:DE:ABXXXX"}, {"ecli": "abc"}, {"authority_id": 10}, {"name": "LG Bonn", "xjustiz": "A1000"},
                 {"name": "Amtsgericht Erding"}]:
        out.append(q("/courts/lookup", args))
    for args in [{"limit": 6}, {"limit": 3, "offset": 15}, {"limit": 3, "offset": 10000}]:
        out.append(q("/courts/mapping", args))
    # court chains: Chamfer (verwaltung + ort), Lathe (zivil + ort/ortk), Taper module, earlier parity set
    for plz, ort in [("85435", "Erding"), ("80331", "München"), ("10115", "Berlin"), ("50667", "Köln"), ("01067", "Dresden"),
                     ("24103", "Kiel"), ("99084", "Erfurt"), ("54636", None), ("63065", "Offenbach am Main")]:
        for matter in ["verwaltung", "zivil", "sozial", "arbeit", "familie"]:
            args = {"plz": plz, "matter": matter}
            if ort:
                args["ort"] = ort
            out.append(q("/resolve/court", args))
    for args in [{"plz": "00000", "matter": "zivil"}, {"plz": "10115", "ortk": "__missing", "matter": "zivil"},
                 {"place_id": "place:jz:10115:BERLIN", "matter": "straf"}, {"place_id": "place:ags:09162000", "matter": "zivil"},
                 {"plz": "123", "matter": "zivil"}, {"plz": "80331", "matter": "unknown"}, {"matter": "sozial"}, {"plz": "80331"},
                 {"plz": "85435", "matter": "zivil", "ort": "Ort ohne Gericht"}]:
        out.append(q("/resolve/court", args))
    # authorities: the kinds the Taper place view and Chamfer query, across Länder
    for ags in ["09177117", "09162000", "11000000", "02000000", "05315000", "06412000", "14612000", "01002000", "06435014", "16051000"]:
        for kind in ["auslaenderbehoerde", "sozialamt", "asylblg_behoerde", "jobcenter", "jugendamt", "wohngeldstelle", "standesamt", "sgb2_traeger"]:
            out.append(q("/resolve/authority", {"ags": ags, "kind": kind}))
    for args in [{"ags": "00000000", "kind": "jobcenter"}, {"place_id": "place:jz:10115:BERLIN", "kind": "jobcenter"},
                 {"place_id": "place:ags:09162000", "ags": "09162000", "kind": "jobcenter"}, {"kind": "amtsgericht", "ags": "09162000"},
                 {"kind": "x", "ags": "09162000"}, {"kind": "jobcenter"}, {"ags": "09162000"},
                 {"ags": "09162000", "kind": "asylblg_behoerde", "status": "duldung"},
                 {"ags": "09162000", "kind": "asylblg_behoerde", "status": "recognised", "status_since": "2026-10-15", "as_of": "2026-11-02", "ewf": "true"},
                 {"ags": "09162000", "kind": "sgb2_traeger", "status": "bogus", "months_of_stay": "x1"}]:
        out.append(q("/resolve/authority", args))
    for args in [{"place_id": "place:ags:09162000", "kind": "jobcenter"}, {"place_id": "place:jz:10115:BERLIN", "matter": "zivil"},
                 {"place_id": "place:jz:80331:MUENCHEN", "matter": "sozial"}, {"place_id": "place:ags:09162000", "matter": "zivil"},
                 {"place_id": "place:ags:09162000", "matter": "zivil", "kind": "jobcenter"}, {"place_id": "abc"}, {"place_id": "place:ags:09162000"},
                 {"place_id": "place:ags:09162000", "kind": "sozialamt", "benefit_chapter": "3"}]:
        out.append(q("/resolve/competence", args))
    for case in benefit_cases:
        out.append(("GET", "/taper" + case["url"], {}, None))
    # research: law (live Kerf on both sides), court and authority components, invalid scopes
    for args in ([{}, {"q": "Bürgergeld"}, {"q": "Bürgergeld", "act_id": "fed_sgb_2"}, {"act_id": "missing", "at": "2020-01-01"},
                 {"act_id": "fed_bgb", "norm": "§ 2", "at": "2020-01-01", "known_at": "2026-11-25T00:00:00Z"},
                 {"act_id": "fed_bgb", "norm": "§ 2", "known_at": "2026-11-25T00:00:00Z"},
                 {"plz": "10115", "matter": "zivil", "ags": "09162000", "kind": "jobcenter"}, {"plz": "54636", "matter": "zivil"},
                 {"q": "steuer", "at": "2020-01-01"}, {"plz": "00000", "matter": "unknown"}, {"ags": "bad", "kind": "x"},
                 {"act_id": "../../secret"}, {"q": " "}, {"q": ""}, {"q": "x", "limit": 26}, {"q": "x", "unsupported": "true"},
                 {"act_id": "fed_bgb", "at": "2020-13-01"}, {"act_id": "fed_bgb", "at": "2020-01-01", "known_at": "abc"},
                 {"act_id": "fed_bgb", "at": "2020-01-01", "known_at": "2026-11-25T00:00:00"}, {"act_id": "fed_sgb_2", "norm": "§ 7"}]
                 + [{"act_id": "fed_bgb", "at": at} for at in ["2020-02-30", "2020-1-1", "abc", "2020/01/01", "2020-01-01T00:00:00",
                     "2020-01-01T00:00:00Z", "2020-01-01T05:00:00", "2020-01-01x", "2020-01-01Tzz", "20200101", "1577836800", "",
                     "2020-01-01T00:00:00+01:00", "0999-01-01"]]
                 + [{"act_id": "fed_bgb", "at": "2020-01-01", "known_at": k} for k in ["2026-11-25", "2026-11-25 00:00:00Z", "2026-11-25T00:00Z",
                     "2026-11-25T00:00:00.123456789Z", "2026-11-25T25:00:00Z", "2026-11-25T00:00:00+0100", "2026-11-25T00:00:00+01",
                     "1700000000", "2026-11-25Tab", "2026-11-25_00:00:00Z", "2026-11-25T00:00:00.5-03:30"]]):
        out.append(q("/research", args))
    return out


def detail_cases(origin):
    """Authority and court detail pages for ids the live answers name (plus unknown ids)."""
    out = []
    ids = set()
    for ags in ["09177117", "09162000", "11000000"]:
        for kind in ["auslaenderbehoerde", "jobcenter", "sozialamt"]:
            s, h, b = request(origin, "GET", f"/taper/resolve/authority?ags={ags}&kind={kind}")
            for m in re.finditer(rb'"id":(\d+)', b):
                ids.add(int(m.group(1)))
    for i in sorted(ids)[:40]:
        out.append(("GET", f"/taper/authorities/{i}", {}, None))
    s, h, b = request(origin, "GET", "/taper/courts?q=Amtsgericht&limit=12")
    for cid in sorted(set(re.findall(rb'"court_id":"([^"]+)"', b)))[:12]:
        out.append(("GET", "/taper/courts/" + cid.decode().replace("/", "%2F"), {}, None))
    for p in ["/taper/authorities/99999999", "/taper/authorities/bad", "/taper/courts/court:de:X9999", "/taper/courts/bad",
              "/taper/authorities/1?snapshot_id=previous", "/taper/courts/court%3Ade%3AX%2F1"]:
        out.append(("GET", p, {}, None))
    return out


def platform_cases():
    html = {"Accept": "text/html,application/xhtml+xml"}
    out = [("GET", p, {}, None) for p in ["/", "/taper/", "/health", "/docs", "/redoc", "/taper/docs", "/taper/redoc",
                                         "/taper/docs/oauth2-redirect", "/openapi.json", "/taper/openapi.json", "/favicon.svg",
                                         "/favicon.ico", "/assets/sntiq-api.368e603c02.css", "/assets/sntiq-api.368e603c02.js",
                                         "/assets/fonts/InterVariable.woff2", "/assets/fonts/InterVariable-Italic.woff2",
                                         "/assets/fonts/IBMPlexMono-Regular-latin.woff2", "/assets/fonts/IBMPlexMono-Regular-cyrillic.woff2",
                                         "/assets/fonts/nope.woff2", "/assets/fonts/LICENSE", "/assets/fonts/", "/assets/sntiq-api.0000000000.css",
                                         "/taper", "/taper?x=1", "/health?x=1", "/nope", "/stats", "/graph", "/resolve/court?plz=10115&matter=zivil",
                                         "/taper/nope", "/kerfx", "/chamfer", "/chamfer/"]]
    out += [("GET", "/", html, None), ("GET", "/taper/", html, None), ("GET", "/", {"Accept": "application/json"}, None),
            ("GET", "/taper/", {"Accept": "*/*"}, None)]
    out += [(m, p, {}, None) for m, p in [("HEAD", "/taper/health"), ("HEAD", "/"), ("HEAD", "/openapi.json"), ("HEAD", "/taper/openapi.json"),
                                          ("HEAD", "/taper/docs/oauth2-redirect"), ("POST", "/taper/health"), ("POST", "/"), ("POST", "/openapi.json"),
                                          ("GET", "/chamfer/letter"), ("PUT", "/chamfer/letter"), ("DELETE", "/taper/places?q=x"),
                                          ("OPTIONS", "/taper/health"), ("OPTIONS", "/chamfer/letter"), ("POST", "/nope")]]
    fwd = {"Host": "api.sntiq.com", "X-Forwarded-Proto": "https"}
    out += [("GET", "/taper/health/?a=1", fwd, None), ("GET", "/docs/", fwd, None), ("GET", "/taper/courts/x/", fwd, None),
            ("POST", "/chamfer/letter/", fwd, None), ("GET", "/taper/research/", fwd, None), ("GET", "/nope/", fwd, None)]
    for path, origin, method, hdrs in [("/chamfer/letter", "https://sntiq.com", "POST", "content-type"),
                                       ("/chamfer/letter", "https://evil.example", "POST", "content-type"),
                                       ("/taper/health", "https://sntiq.com", "GET", None), ("/taper/health", "https://sntiq.com", "DELETE", None),
                                       ("/chamfer/letter", "https://sntiq.com", "POST", "x-custom"),
                                       ("/chamfer/letter", "https://evil.example", "PUT", "x-custom"),
                                       ("/nope", "http://localhost:3000", "GET", None), ("/chamfer/letter", "https://www.sntiq.com", "POST", "Content-Type, Accept")]:
        h = {"Origin": origin, "Access-Control-Request-Method": method}
        if hdrs:
            h["Access-Control-Request-Headers"] = hdrs
        out.append(("OPTIONS", path, h, None))
    for origin in ["https://sntiq.com", "https://evil.example", "http://127.0.0.1:3000"]:
        for p in ["/taper/health", "/", "/assets/fonts/InterVariable.woff2", "/nope", "/taper/places?q=Erding"]:
            out.append(("GET", p, {"Origin": origin}, None))
    out.append(("GET", "/", {"Origin": "https://sntiq.com", "Accept": "text/html"}, None))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--expected", required=True)
    ap.add_argument("--actual", required=True)
    ap.add_argument("--cases", help="products/taper/tests/benefit_cases.json")
    ap.add_argument("--output")
    ap.add_argument("--pause", type=float, default=0.02)
    a = ap.parse_args()
    benefit = json.load(open(a.cases)) if a.cases else []
    cases = platform_cases() + taper_cases(benefit) + detail_cases(a.expected)
    results, groups = [], {}
    for method, path, headers, body in cases:
        sides = []
        for side, origin in (("expected", a.expected), ("actual", a.actual)):
            t = time.monotonic()
            status, h, data = request(origin, method, path, headers, body)
            sides.append((status, h, data, round(time.monotonic() - t, 3)))
            time.sleep(a.pause)
        (s1, h1, b1, t1), (s2, h2, b2, t2) = sides
        diffs = []
        if s1 != s2:
            diffs.append(f"status {s1} != {s2}")
        for k in HEADERS:
            v1, v2 = h1.get(k), h2.get(k)
            if v1 != v2:
                diffs.append(f"header {k}: {v1!r} != {v2!r}")
        if vary(h1.get("vary")) != vary(h2.get("vary")):
            diffs.append(f"header vary: {h1.get('vary')!r} != {h2.get('vary')!r}")
        k1, v1 = body_view(h1.get("content-type"), b1) if method != "HEAD" else ("none", None)
        k2, v2 = body_view(h2.get("content-type"), b2) if method != "HEAD" else ("none", None)
        extra = {}
        if (k1, v1) != (k2, v2):
            diffs.append("body " + (first_difference(v1, v2) or f"{k1} != {k2}"))
        if diffs:
            extra["class"] = classify(path, [s1, s2], (k1, k2), (v1, v2)) if not any(d.startswith("header") for d in diffs) else "unexplained"
        group = path.split("?")[0]
        group = "/taper/authorities/{id}" if group.startswith("/taper/authorities/") else "/taper/courts/{id}" if group.startswith("/taper/courts/court") or group in ("/taper/courts/bad",) else group
        groups.setdefault(f"{method} {group}", [0, 0])
        groups[f"{method} {group}"][0 if not diffs else 1] += 1
        results.append({"method": method, "path": path, "headers": headers, "status": [s1, s2],
                        "kind": k1, "equal": not diffs, "differences": diffs, "seconds": [t1, t2], **extra,
                        "sha256": [hashlib.sha256(b1).hexdigest(), hashlib.sha256(b2).hexdigest()]})
        if diffs:
            print("DIFF", extra.get("class"), method, path, diffs[:3], flush=True)
    equal = sum(r["equal"] for r in results)
    classes = {}
    for r in results:
        if not r["equal"]:
            classes[r["class"]] = classes.get(r["class"], 0) + 1
    summary = {"expected": a.expected, "actual": a.actual, "cases": len(results), "equal": equal, "different": len(results) - equal, "difference_classes": classes,
               "by_route": {k: {"equal": v[0], "different": v[1]} for k, v in sorted(groups.items())}}
    if a.output:
        with open(a.output, "w") as f:
            json.dump({"summary": summary, "cases": results}, f, indent=1, ensure_ascii=False)
    print(json.dumps({k: summary[k] for k in ("cases", "equal", "different", "difference_classes")}))
    return 0 if equal == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
