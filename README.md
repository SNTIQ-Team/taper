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

The [24 December 2026 reviews](products/taper/src/ingest/service_reviews.json) cover 695 municipal service lookups in 167 groups. Each review requires the exact recorded service, territory and office set. The data also records the Stendal reception desk separately. The [boundary tests](products/taper/tests/check_service_reviews.py) cover shared premises, intake offices, different benefit phases and adjacent municipalities.

Run the Rust tests with `cargo test --locked`. To check the reviewed responses against a local register from this release, run

```sh
python3 products/taper/tests/check_service_reviews.py --binary target/debug/sntiq-taper --db /path/to/taper.sqlite
```

## License

Code: [Apache License 2.0](LICENSE). Original documentation and annotations: [CC BY 4.0](LICENSE-CC-BY-4.0). Third-party material has its own terms: [LICENSING.md](LICENSING.md).

Taper provides information. It does not replace legal advice.
