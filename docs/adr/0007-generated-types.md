# ADR-0007: Types generated from schemas

## Status

Accepted, 2026-12-11. The root generators have since been retired. The schema contracts and verification requirements remain.

## Code

`build.rs`, `Cargo.toml`, `schemas/package.json`, `schemas/reports/`, `schema-validation.mts`, `schema-validation.cases.mts`

## Context

[The Rust rules](../../.claude/rules/rust.md) cover Rust hook types and build failures. [The docs rules](../../.claude/rules/docs.md) distinguish the Rust references from the checked-in TypeScript tables. Generation and validation are different checks: compiling against a snapshot cannot establish that it matches a newer schema or upstream release.

## Decisions

- `build.rs` feeds typify the top-level `schemas/<name>.schema.json` files and the three `MANIFEST_HOOK_SCHEMAS` entries under `schemas/manifests/`. Keep those paths in `Cargo.toml`’s package include list, alongside the Codex grammar, Oxc Jest snapshot, Oxcgen patch and root `package.json`. The Rust modules in `src/generated.rs` consume the generated wire types. Other manifests and report schemas do not enter that build.
- `npm --prefix schemas run generate` refreshes the inputs listed in `schemas/package.json`. The two Codex generators resolve the root npm lockfile version by default. Oxc uses `Cargo.lock`; the Claude generator uses the SDK installed from `schemas/package-lock.json`. The command also retrieves external schemas and is not an offline freshness check. [Schema drift](../../.github/workflows/schema-drift.yml) deliberately selects newer SDK and release inputs. A drift result is not a substitute for testing the checked-in contracts.
- Compare the hand-maintained Codex tools and Hermes projections with their pinned sources when changing them. `schemas/codex-tools.schema.json` reflects the command field, both `SpawnAgentArgs` layouts and tagged text items from the pinned Codex Rust handlers and protocol. The hook uses the prompt fields, not a second implementation of Codex agent creation. [Antigravity’s native tables](https://antigravity.google/docs/hooks.md) describe `invoke_subagent` as a `Subagents` array, whereas live Antigravity App `2.43.1` and `agy` `1.6.4` (`learning/genai/api/interactions/proto/agent_tools.proto`, `InvokeSubagentCall`) emit a flat `{ TypeName, Role, Prompt, Model?, Workspace? }` single-subagent object. `AntigravityInvokeSubagentArgs` accepts both layouts with open `additionalProperties`, and the Antigravity adapter normalizes and validates every spec before enriching it.
- Install both locks (`npm ci` and `npm --prefix schemas ci`). `npm run test:contracts` runs `generate:local` in a private fixture, compares all six Claude and Antigravity hook, tool and manifest schemas with the snapshots and exercises a stale TypeScript owner. This does not refresh network inputs. `cargo test --locked --example agent_vs_codemap` checks the report schema against `VisualWidgets` without running a benchmark.
- `npm run test:contracts` derives the expected TypeScript inventories from the schema inputs, then compares the formatted compiler output with each declaration. Neither compiler changes the JSON inputs. The documentation compiler uses `compileFromFile` with `additionalProperties: false` and no banner for `docs/_generated/**/*.schema.json`, `schemas/manifests/*.schema.json` and `schemas/reports/visual-widgets.schema.json`. The CLI uses a different filename convention for unnamed roots.
- After regenerating the Rust-owned inputs, refresh only named files in `docs/_generated/types/` from the repository root. List each output basename once, including any new declarations. The [documentation check](../../schema-validation.cases.mts) rejects unknown names and disables updates in CI. Without a selector it only verifies the checked-in files:

  ```sh
  CODEMAP_UPDATE_DOC_TYPE=impact.input.schema.ts,impact.output.schema.ts node --test --test-name-pattern='documentation compiler' schema-validation.cases.mts
  npm run test:contracts
  ```

  The check compiles and formats the entire set before publishing. It rejects missing or stale unselected declarations, extra files, links and changes to the output directory or its files during compilation. Review any conflict before retrying.

  Updates stage in the private sibling directory `docs/_generated/types.update/`. The check compares the original files’ identities and bytes before installing replacements without overwriting newly created paths. Publication is **not** atomic across files. A failed update attempts to restore the original files. If rollback conflicts or the process stops, inspect the staging directory and its `.prior` files before reconciling changes and rerunning the check.

- For every other report in `schemas/reports/`, derive the sibling `.schema.ts` from `.schema.json` using the CLI naming convention. For example:

  ```sh
  node_modules/.bin/json2ts --bannerComment='' --unknownAny -i schemas/reports/cargo-metadata.schema.json -o schemas/reports/cargo-metadata.schema.ts
  npm run format -- schemas/reports/cargo-metadata.schema.ts
  ```

  The Rust `VisualWidgets` type owns its own report schema (`cargo run --release --example agent_vs_codemap -- --schema-only`). The report commands do not refresh all of `docs/_generated/types/`. The tables use `.ts`, not `.d.ts`, so `skipLibCheck` cannot hide errors in them.

- `schema-validation.mts` binds schemas to their types. Consumers import compiled validators directly. Keep runtime Ajv imports confined to that owner and strict mode enabled. `src/mcp.rs` strips non-standard unsigned integer formats from MCP schemas; `generate:manifests` in `schemas/package.json` does the same for Codex hook manifests while preserving `minimum: 0`.
- `Cargo.toml` enables the `url-url` feature of `tower-lsp-server`, so the LSP `Uri` type is `url::Url`, which owns the conversion between URIs and file paths.
