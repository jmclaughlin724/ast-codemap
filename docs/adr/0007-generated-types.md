# ADR-0007: Types generated from schemas

## Status

Accepted, 2026-12-11.

## Code

`build.rs`, `scripts/generate-types.mts`, `scripts/report-types.ts`, `scripts/validators.mts`, `Cargo.toml`

## Context

[`.claude/rules/rust.md`](../../.claude/rules/rust.md) owns where the Rust hook types come from and how `build.rs` reports a failure. [`.claude/rules/release.md`](../../.claude/rules/release.md) owns `npm run types`. This record holds the other generation decisions.

## Decisions

- `build.rs` generates Rust types with typify (`TypeSpace::add_root_schema` and `to_stream`) from the top-level `schemas/<name>.schema.json` files only. The subdirectories of `schemas/` hold schemas for other consumers.
- `scripts/generate-types.mts` writes `.ts` and not `.d.ts`, because `skipLibCheck` skips project `.d.ts` files too.
- `scripts/report-types.ts` is the one declaration of every data file that a script writes. `npm --prefix schemas run generate:reports` turns each root type into a schema under `schemas/reports/`.
- `scripts/validators.mts` is the one place that binds a schema to its type; no other script or `.claude/hooks/` module imports runtime `ajv` (enforced natively by `.oxlintrc.json` `eslint/no-restricted-imports` with `excludeFiles: ["scripts/validators.mts"]` and verified by `xtask/src/tidy.rs`). Both Ajv instances run in strict mode. Because `src/mcp.rs` strips non-standard `uint`/`uint32` schemars formats from MCP schemas and `schemas/package.json` `generate:manifests` strips `uint`/`uint64` formats from `codex-plugin-hooks.schema.json` (preserving `minimum: 0`), `validators.mts` registers zero custom `formats` and declares only `keywords: ["example"]` for the draft-07 MCP registry `server.schema.json`.
- `scripts/check-schemas.cases.mts` (`npm run check:schemas`) validates every tracked JSON Schema against degenerate empty-object definitions (`{"type": "object", "properties": {}}` without `additionalProperties`) and verifies live and captured third-party outputs against `schemas/reports/`.
- `Cargo.toml` enables the `url-url` feature of `tower-lsp-server`, so the LSP `Uri` type is `url::Url`, which owns the conversion between URIs and file paths.
