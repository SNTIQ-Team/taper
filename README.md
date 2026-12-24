# Taper

Find German authorities and courts for a place and matter, with sources and appeal routes where available.

[Open Taper](https://sntiq.com/dt/taper) · Part of the free legal tools by [SNTIQ](https://sntiq.com): [Kerf](https://github.com/SNTIQ-Team/kerf), [Taper](https://github.com/SNTIQ-Team/taper), [Chamfer](https://github.com/SNTIQ-Team/chamfer), [Lathe](https://github.com/SNTIQ-Team/lathe)

This is the current Rust implementation. The earlier one is in [taper-archive](https://github.com/SNTIQ-Team/taper-archive). The web interface is published in [tools](https://github.com/SNTIQ-Team/tools).

## Layout

| Path | Contents |
| --- | --- |
| `products/taper` | Register imports, resolver, HTTP API and MCP tools |
| `products/taper-ui` | Search form, result tree and map layout |
| `products/chamfer-export` | Standalone library for exporting letters to DOCX and PDF |
| `products/mcp-skills` | Research workflows for MCP clients |

## Build and run

You need Rust 1.95 or later and a C compiler.

```sh
cargo build --locked -p sntiq-taper
cargo run --locked -p sntiq-taper -- --db /path/to/taper.sqlite serve --port 8001
```

The [public API](https://api.sntiq.com/taper/docs) needs no installation. A local reader needs a Taper SQLite register built from the corresponding source snapshots. The [earlier JSONL export](https://huggingface.co/datasets/SNTIQ-Team/taper) has a different format. For an MCP client, run `sntiq-taper --db FILE stdio`.

## Reading an office lookup

Use an eight-digit municipal code (AGS) and a service. For example, [Wohngeld in Bielefeld](https://api.sntiq.com/taper/resolve/authority?ags=05711000&kind=wohngeldstelle) has multiple working locations and separate application desks.

- `resolved` identifies a single primary office. When several locations may be responsible, read `candidates` and check `needs` before choosing a location.
- `filing_offices` lists places where applications can be handed in. `related_offices` keeps other offices returned by the source, including accommodation and parent bodies. These two lists are separate from the primary count.
- `service_role` and `service_contact` describe the work and contact details for the requested service. Keep visitor and postal addresses distinct.
- Where available, `service_review.scope_de` explains the scope in German. Its `sources` include the original URLs, observation times and SHA-256 digests. Check `service_reviews` for alternative outcomes when benefit facts are missing.
- For a state reception facility, supply its location. If the route is known but the register lacks a matching office, `routing.attempted_kind` and `routing.attempted_rules` explain the search. No office is selected in that case.

The [24 December 2026 reviews](products/taper/src/ingest/service_reviews.json) cover 695 municipal service lookups in 167 original groups. The two Rotenburg (Wümme) groups each have a separate rule for the four members of the Samtgemeinde Zeven. Five towns in the Ravensburg group have additional local guidance. This gives 174 disjoint rules by service and territory. Each review requires the exact recorded service, territory and office set. The data also records the Stendal reception desk separately. The [boundary tests](products/taper/tests/check_service_reviews.py) cover shared premises, intake offices, different benefit phases and adjacent municipalities.

For [Wohngeld in Zeven](https://api.sntiq.com/taper/resolve/authority?ags=03357057&kind=wohngeldstelle), the [local BürgerService](https://www.zeven.de/Rathaus/Dienstleistungen/Wohngeld.html) accepts forms for forwarding. Both county branches remain visible. In [Friedrichskoog](https://api.sntiq.com/taper/resolve/authority?ags=01051034&kind=asylblg_behoerde), the [district service listing](https://pvog.fitko.net/suchdienst/api/v2/organisationunits/titles?ars=010515166034&lbId=L100012.LB.8970307) distinguishes the specialist department from the general district entry. [Aachen](https://serviceportal.aachen.de/suche/-/vr-bis-detail/dienstleistung/3248/show) handles owner subsidies centrally and directs tenants outside Aachen-Mitte to their district offices.

For [Wohngeld in Fronreute](https://api.sntiq.com/taper/resolve/authority?ags=08436096&kind=wohngeldstelle), the [municipality accepts applications](https://www.fronreute.de/rathaus-service/buergerservice/aus-dem-rathaus) at [both town halls](https://www.fronreute.de/rathaus-service/verwaltung/kontakt-oeffnungszeiten). Blitzenreute and Fronhofen have separate addresses, phone numbers and office hours. [Isny](https://api.sntiq.com/taper/resolve/authority?ags=08436049&kind=wohngeldstelle) directs applicants to [its social affairs office](https://www.isny.de/rathaus-politik/stadtverwaltung/ihre-haeufigsten-fragen-zu-sozialen-leistungen-wohngeld.html). These local filing offices appear only in their respective municipalities. Both county branches remain visible for casework across all 36 towns.

Run the Rust tests with `cargo test --locked`. To check the reviewed responses against a local register from this release, run

```sh
python3 products/taper/tests/check_service_reviews.py --binary target/debug/sntiq-taper --db /path/to/taper.sqlite
```

## License

Code: [Apache License 2.0](LICENSE). Original documentation and annotations: [CC BY 4.0](LICENSE-CC-BY-4.0). Third-party material has its own terms: [LICENSING.md](LICENSING.md).

Taper provides information. It does not replace legal advice.
