# Taper

Find German authorities and courts for a place and matter, with sources and appeal routes where available.

[Open Taper](https://sntiq.com/dt/taper) · Part of the free legal tools by [SNTIQ](https://sntiq.com): [Kerf](https://github.com/SNTIQ-Team/kerf), [Taper](https://github.com/SNTIQ-Team/taper), [Chamfer](https://github.com/SNTIQ-Team/chamfer), [Lathe](https://github.com/SNTIQ-Team/lathe)

This is the current Rust implementation. The earlier one is in [taper-archive](https://github.com/SNTIQ-Team/taper-archive). The web interface is published in [tools](https://github.com/SNTIQ-Team/tools).

## Layout

| Path | Contents |
| --- | --- |
| `products/taper` | Register imports, resolver, HTTP API and MCP tools |
| `products/taper-ui` | Search form, result tree and map layout |
| `products/chamfer-export` | DOCX and PDF export of letters, served by the same API |
| `products/mcp-skills` | Research workflows for MCP clients |

## Build and run

You need Rust 1.95 or later and a C compiler.

```sh
cargo build --locked -p sntiq-taper
cargo run --locked -p sntiq-taper -- --db /path/to/taper.sqlite serve --port 8001
```

The register is published as a [dataset](https://huggingface.co/datasets/SNTIQ-Team/taper). To use it from an MCP client, run `sntiq-taper --db FILE stdio`. The [public API](https://api.sntiq.com/taper/docs) needs no installation.

Run the tests with `cargo test --locked`.

## License

Code: [Apache License 2.0](LICENSE). Original documentation and annotations: [CC BY 4.0](LICENSE-CC-BY-4.0). Third-party material has its own terms: [LICENSING.md](LICENSING.md).

Taper provides information. It does not replace legal advice.
