---
paths:
  - "src/**"
  - "build.rs"
  - "benches/**"
  - "examples/**"
  - "tests/**"
  - "xtask/**"
  - "Cargo.toml"
  - "schemas/*.schema.json"
---

# Rust source

- `src/lang/**`, `src/resolve/**`, `src/store.rs` and `src/graph.rs` import nothing from `src/cli.rs`, `src/mcp.rs`, `src/lsp.rs`, `src/hooks.rs`, `src/hooks/**` or `src/main.rs`, because the core serves every interface. Check: `./scripts/codemap diagnostics --json` reports no boundary violation.
- The shared hook core `src/hooks/policy.rs`, `src/hooks/write_intent.rs`, `src/hooks/mcp_args.rs` and `src/hooks/shell.rs` imports none of the harness adapters `src/hooks/claude.rs`, `src/hooks/codex.rs`, `src/hooks/antigravity.rs`, `src/hooks/antigravity_queue.rs` or `src/hooks/hermes.rs` (`.codemap.toml` rule `hooks-core-no-adapters`, direct imports only, because the core files import shared items from `src/hooks.rs`, which declares every adapter module, so a transitive rule would flag that parent edge), because every adapter calls the core and a core-to-adapter edge would tie one harness's wire format to all of them. Check: `./scripts/codemap diagnostics --json` reports no boundary violation.
- Several processes write one index at once (two `SessionStart` hooks, a `FileChanged` hook, the MCP server and the CLI). A write that adds to stored values re-reads, inside `Store::write`, the value it started from, because a read made before the transaction can be stale. Check: `cargo test --test cli concurrent_history_updates_count_each_commit_once`.
- The index file name holds `SCHEMA_VERSION` (`src/store.rs`). Raise it when a table or column changes, because an older index is not migrated. An extractor change needs no raise: each `files` row records the package version and content hash of the binary that extracted it (`files.extractor`), and a sync by a different binary extracts that row again while identical binary copies reuse it. Check: `cargo test --test cli identical_codemap_binary_copies_reuse_extraction`.
- A test returns `Result` and fails with `bail!`. `Cargo.toml` denies `as` conversions, `#[allow]`, `unwrap`, `expect` and the panicking macros, and forbids `unsafe`, in every target. The bench's `main` returns a `Result` instead of using `criterion_main!`, and `build.rs` reports a failure with `cargo::error`.
- Callgrind instruction benchmarks (`benches/instructions.rs`, `.github/workflows/instructions.yml`) must remove `.sqlite3`, `-wal`, and `-shm` files before measuring fresh-index workloads (`sync first`, `history_update full`) so `base` and `head` never compare an empty database against a reused database with freelist/WAL overhead. Before changing `[profile.release]` (`codegen-units`, `lto`) to chase a benchmark regression, confirm whether the identical commit reproduces the same instruction count as both `base` and `head`.
- Hook input and output types come from `schemas/*.schema.json` through `build.rs`. Refresh a schema with `npm run generate` in `schemas/`; write no hook type by hand. While `https://antigravity.google/schemas/v1/hooks.json` returns HTTP 404 (checked weekly in `.github/workflows/schema-drift.yml`), `schemas/antigravity-hooks.ts` declares its wire format from `antigravity.google/docs/hooks.md` and `generate:antigravity` turns it into a schema; replace it with the upstream schema as soon as Antigravity publishes one.
- Place each test by the boundary it crosses ([ADR-0017](../../docs/adr/0017-test-placement-and-repository-checks.md)), because one integration binary per boundary keeps linking and test scheduling single (Cargo book, "Integration tests") and repository checks then run without compiling the product's tests. A test that runs the `codemap` binary (CLI, MCP or LSP over stdio, a hook over stdin) goes in the module of `tests/cli/main.rs` named after the `src/` owner it covers, and builds its fixtures and hook inputs through `tests/cli/support`. A test of one module's logic through its Rust API goes in that module's `#[cfg(test)] mod tests`. A check of repository files (source text, manifests, docs, generated-file freshness) is a `#[test]` in the `xtask` workspace crate.
- Write a module with children as `foo.rs` plus `foo/`, never `foo/mod.rs`, because the Rust Reference encourages that convention over `mod.rs` (`items.mod.outlined.search-mod`). ADR-0017 denies `clippy::mod_module_files` in `[workspace.lints.clippy]` to enforce it.
