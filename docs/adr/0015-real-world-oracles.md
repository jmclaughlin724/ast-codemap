# ADR-0015: Real-world oracles and their floors

## Status

Accepted, 2026-12-11.

## Evidence

`docs/_generated/` holds the recorded oracle measurements and differential-sync results. This record describes the methodology and required checks. The independent oracle runners, regression floors, fixture tests and strict Inspector driver no longer have an implementation. The snapshots and Rust tests cannot certify a new binary.

## Context

The first oracle graded one target file of a single corpus and failed on nothing. A result from codemap is credible only when a tool that shares no code with codemap gives the same answer on real repositories, for every language and feature that the docs claim, and when a regression fails a command.

## Decisions

### Corpora

- The recorded polyglot runs used pinned corpora alongside `grafana/grafana` (primary TypeScript + Go + Jest monorepo oracle and headless agent benchmark) and `microsoft/vscode` (large-scale TypeScript + Rust resource and differential-sync tier): `psf/requests` (Python, a CODEOWNERS file), `junegunn/fzf` (Go), `BurntSushi/ripgrep` (Rust) and `cli/cli` (Go, a CODEOWNERS file of 11 rules). Each is a full clone at a pinned commit in `target/bench/<name>`; a shallow clone or another commit is an error, because history and every figure depend on the commit.
- `cli/cli` requires Go 1.27 (`go.mod`), so its packages are not listed with the installed toolchain; `fzf` (Go 1.23) is the Go import corpus, and `cli/cli` serves history and CODEOWNERS, which need no Go toolchain.

### Oracles

- TypeScript and JavaScript: the TypeScript compiler API, resolving through a host that sees only files inside the corpus. The corpus sits inside this repository, and an unrestricted host resolved `react` to this repository's `node_modules/@types/react` instead of the corpus's `node_modules/react`, which made 674 correct codemap edges look wrong.
- Reference kinds come from the specifier's parent node: `import` (type-only through `phaseModifier`), `export ... from`, `import x = require()`, `require()` and AMD `define([...])` calls, `import()`, `import("x").T` and `declare module "x"`. A specifier in any other position stops the oracle, so a new form is classified before it is counted.
- Python: `ruff analyze graph`, with and without `--type-checking-imports`, against codemap's `python` and `python_type` edges. Go: `go list -e -test -json` (`Imports`, `TestImports`, `XTestImports`) against codemap's `go` edges projected to package directories. Rust: `rust-analyzer symbols` for the kinds tree-sitter-rust's `tags.scm` defines.
- PageRank: `networkx.pagerank` on the oracle's weighted graph with the corpus's `[pagerank]` values, in a pinned virtual environment.
- History: code-maat 1.0.4 `coupling` and `main-dev-by-revs` on `git log HEAD --numstat --no-renames`. CODEOWNERS: `hmarr/codeowners` v1.2.1.

### What the oracles measure

- `edges_parsed_importers` and `sampled.transitive_dependents_parsed_importers` grade only importers that codemap parsed (on `grafana/grafana`, codemap parses 100% of JS/TS files with 0 unparsed files). `codemap_unparsed_files` and each symbol query's `false_negatives_in_unparsed_files` name any unparsed files.
- Covering tests are graded against each package's own `jest --listTests`; codemap applies Jest's default `testMatch` and reads static JSON Jest configuration (`jest.config.json` and `package.json` `jest`), while dynamic `jest.config.*` files produce an index note (`docs/usage-guide.mdx`), so a helper under `__tests__` that a package's `testPathIgnorePatterns` excludes counts against codemap.
- Coupling degrees differ by one where codemap follows renames (`git log --follow`) and code-maat does not; both compute `floor(200 * shared / (revs_a + revs_b))`.

### Incremental sync

- The differential check requires 20 consecutive first-parent commits of each corpus in two clones, `codemap index` in one and `codemap index --full` in the other after each commit, and a failure on any row that differs. Every row of every index table counts, duplicates included, except row ids (each clone numbers its own rows), `files.mtime_ns` (each checkout writes its own times), `meta` keys ending in `_fingerprint` (change-detection caches built from modification times), `hook_seen` (agent session state) and the full-text tables (derived from `symbols`). Absolute paths become `<root>`, because the clones live in different folders. The snapshot tests must detect a deleted row, a duplicated row, a stale hash and a changed history count.

### Independent MCP client

- The strict MCP Inspector check must list the tools of `codemap mcp` through the MCP Inspector CLI and call each one, validating every result against its published output schema, because codemap's own tests use the same `rmcp` crate as the server. The MCP conformance suite tests only HTTP servers, so it does not apply to a stdio server.

### Floors

- Every metric requires a floor set to the measured value rounded down to three decimals. An oracle exits nonzero when a value falls below its floor, when a metric has no floor, and when a floor names a metric that is no longer measured. A fix that raises a value raises its floor in the same commit.
