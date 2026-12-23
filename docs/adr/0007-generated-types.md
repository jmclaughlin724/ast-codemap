# ADR-0007: Types generated from schemas

## Status

Accepted, 2026-12-11. The root generators have since been retired. The schema contracts and verification requirements remain.

## Code

`build.rs`, `Cargo.toml`, `schemas/package.json`, `schemas/reports/`, `schema-validation.mts`

## Context

[The Rust rules](../../.claude/rules/rust.md) cover Rust hook types and build failures. [The docs rules](../../.claude/rules/docs.md) distinguish the Rust references from the checked-in TypeScript tables. Generation and validation are different checks: compiling against a snapshot cannot establish that it matches a newer schema or upstream release.

## Decisions

- `build.rs` feeds typify the top-level `schemas/<name>.schema.json` files and the three native hook manifest schemas under `schemas/manifests/`. Other manifests and report schemas have separate consumers.
- `npm --prefix schemas run generate` refreshes only the inputs listed in `schemas/package.json`. It does not reconstruct the checked-in Codex tool, Hermes, report or other upstream projections that have no generator. Compare those contracts with the pinned source when changing them. `schemas/codex-tools.schema.json` reflects the command field, both `SpawnAgentArgs` layouts and tagged text items from the pinned Codex Rust handlers and protocol. The hook uses the prompt fields, not a second implementation of Codex agent creation. [Antigravity’s native tables](https://antigravity.google/docs/hooks.md) describe `invoke_subagent` as a `Subagents` array. The Antigravity adapter validates the batch before enriching it, not one tool call per spec.
- `npm run check:types-generated` compares compiler results in memory after Oxfmt. For `docs/_generated/types/` use `compileFromFile` with `additionalProperties: false` and no banner. The CLI uses a different filename convention for unnamed roots. Keep the compiler's CLI naming for the report validators. Neither check rewrites the schemas.
- For the report interfaces in `schemas/reports/`, derive each `.schema.ts` directly from its sibling `.schema.json`, not a second hand-written type. For example, from the root:

  ```sh
  node_modules/.bin/json2ts --bannerComment='' --unknownAny -i schemas/reports/cargo-metadata.schema.json -o schemas/reports/cargo-metadata.schema.ts
  npm run format -- schemas/reports/cargo-metadata.schema.ts
  ```

  The Rust `VisualWidgets` type owns its own report schema (`cargo run --release --example agent_vs_codemap -- --schema-only`). The report commands do not refresh all of `docs/_generated/types/`. The tables use `.ts`, not `.d.ts`, so `skipLibCheck` cannot hide errors in them. Repository-wide generation and a non-mutating freshness check remain unowned.

- `schema-validation.mts` binds schemas to their types. Consumers import compiled validators directly. Keep runtime Ajv imports confined to that owner and strict mode enabled. `src/mcp.rs` strips non-standard unsigned integer formats from MCP schemas; `generate:manifests` in `schemas/package.json` does the same for Codex hook manifests while preserving `minimum: 0`.
- Reject degenerate empty-object definitions (`{"type": "object", "properties": {}}` without `additionalProperties`) and verify live and captured third-party outputs against `schemas/reports/`. Runtime validation of selected inputs does not replace the missing full schema suite. [Release remains blocked](../../.github/RELEASING.md).
- `Cargo.toml` enables the `url-url` feature of `tower-lsp-server`, so the LSP `Uri` type is `url::Url`, which owns the conversion between URIs and file paths.
