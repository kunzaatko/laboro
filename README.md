<p align="center"><img src="docs/assets/banner.jpg" alt="Laboro" width="420"></p>

# Laboro

[![Docs](https://img.shields.io/badge/docs-stable-blue.svg)](https://kunzaatko.github.io/laboro/)
[![Unit Tests](https://github.com/kunzaatko/laboro/actions/workflows/unit-tests.yml/badge.svg?branch=trunk)](https://github.com/kunzaatko/laboro/actions/workflows/unit-tests.yml?query=branch%3Atrunk)
[![Lint](https://github.com/kunzaatko/laboro/actions/workflows/lint.yml/badge.svg?branch=trunk)](https://github.com/kunzaatko/laboro/actions/workflows/lint.yml?query=branch%3Atrunk)
[![Crates.io](https://img.shields.io/crates/v/laboro.svg)](https://crates.io/crates/laboro)
[![Release](https://img.shields.io/github/v/release/kunzaatko/laboro?sort=semver)](https://github.com/kunzaatko/laboro/releases/latest)
[![MSRV](https://img.shields.io/crates/msrv/laboro.svg)](https://github.com/kunzaatko/laboro/blob/trunk/Cargo.toml)
[![License: MIT](https://img.shields.io/crates/l/laboro.svg)](https://github.com/kunzaatko/laboro/blob/trunk/LICENSE)
[![Conventional Commits](https://img.shields.io/badge/Conventional%20Commits-1.0.0-yellow.svg)](https://conventionalcommits.org)
<a href="https://kunzaatko.github.io/"><img src="https://raw.githubusercontent.com/pedromxavier/flag-badges/main/badges/CZ.svg" alt="made in Czechia"></a>

Zotero research workflows over MCP, with a semantic index of your library's
PDFs.

**Documentation: <https://kunzaatko.github.io/laboro/>**

- `laboro mcp` serves Zotero read/write tools and `zotero_semantic_search`
  over stdio, or over Streamable HTTP on your machine, to any MCP client, such
  as Claude Code or Claude Desktop.
- `laboro index sync` parses your PDFs with a [MinerU](https://github.com/opendatalab/MinerU)
  server, chunks them along their structure (sections, equations with their
  context, theorems, tables, figures), embeds the chunks with an
  OpenAI-compatible endpoint such as Ollama, and writes them to one
  [Qdrant](https://qdrant.tech) collection. Search runs dense, keyword (BM25)
  or hybrid.
- `laboro item add` and `item enrich` (and two MCP tools) look up DOIs, ISBNs,
  PMIDs and arXiv IDs with Zotero's translators, add the missing papers with
  their open-access PDFs, and fill empty fields of the items you have; see
  [Adding and enriching items](https://kunzaatko.github.io/laboro/items/).

Qdrant is the only index state; there is no local database. Reruns converge, so
an interrupted `index sync` is simply run again.

## Install

```bash
brew install kunzaatko/tap/laboro
# or
cargo install laboro
# or the prebuilt binary (macOS, Linux)
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/kunzaatko/laboro/releases/latest/download/laboro-installer.sh | sh
```

Windows, building from source and the prerequisites (Zotero 7 with the local
API, Qdrant 1.20+, a MinerU 4.x server, an embedding endpoint) are in
[Getting started](https://kunzaatko.github.io/laboro/getting-started/).

## Quick start

```bash
just services-up && just services-ready        # Qdrant + MinerU in a Podman pod (from a checkout)
mkdir -p ~/.config/laboro && laboro config init > ~/.config/laboro/config.toml
laboro index status                             # is everything reachable?
laboro index sync --collection "Thesis"         # index one collection
claude mcp add zotero -- laboro mcp             # search it from Claude Code
```

## Documentation

- [Getting started](https://kunzaatko.github.io/laboro/getting-started/): install, services, first index
- [Configuration](https://kunzaatko.github.io/laboro/configuration/): file discovery, environment variables, the annotated sample
- [Indexing](https://kunzaatko.github.io/laboro/indexing/): `index extract | sync | rebuild | status | eval`
- [Search](https://kunzaatko.github.io/laboro/search/): dense, keyword and hybrid modes, filters
- [Chunking and enrichment](https://kunzaatko.github.io/laboro/chunking/): how papers become chunks
- [Adding and enriching items](https://kunzaatko.github.io/laboro/items/): `item add | enrich`, PDFs, local writes
- [MCP clients](https://kunzaatko.github.io/laboro/mcp-clients/): Claude Code, Claude Desktop and others; tools and resources
- [Benchmarks](https://kunzaatko.github.io/laboro/benchmarks/): MinerU tiers and the retrieval evaluation

## About the name

**Laboro** is Latin for "I work" or "I toil" (*laborare*), and it's also a piece of hidden history behind the word "robot."

When Karel Čapek was writing the play *R.U.R.* (1920), which introduced the word to the world, he first considered calling the artificial workers *laboři*, from the Latin *labor*. He wasn't satisfied with it and asked his brother Josef, who suggested *roboti*, from the Czech *robota*, meaning forced labor or drudgery.

Laboro takes the road not taken. Like Zotero, whose name is loosely derived from the Albanian *zotëroj* ("to master"), it borrows an old word about effort and mastery and reshapes it into something short and memorable. The tedious work of tagging, enriching and searching your library gets done for you, so you can spend your time reading.

It also starts with *lab*, which suits a research tool, and it happens to sound a bit like *labyrinth*, which is no etymological connection, just a happy accident. A large reference library can feel like a maze, and Laboro is meant to be your Ariadne's thread through it.

## Development

```bash
just setup-dev   # .env + pre-commit hooks
just build
just test
```

See [Contributing](CONTRIBUTING.md) for tool setup, tests and the release
workflow.

## Project map

- [`ARCHITECTURE.md`](ARCHITECTURE.md) — data flow, module boundaries and
  invariants
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — development, testing and release
  guidance
- [`AGENTS.md`](AGENTS.md) — repository instructions for coding agents
- [`docs/`](docs) — the documentation site (Zensical; `just docs` serves it)
- `openspec/` — approved and active capability designs and specifications
