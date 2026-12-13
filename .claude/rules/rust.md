---
paths:
  - "src/**"
  - "build.rs"
  - "benches/**"
  - "examples/**"
  - "tests/**"
  - "Cargo.toml"
  - "schemas/*.schema.json"
---

# Rust source

- `src/lang/**`, `src/resolve/**`, `src/store.rs` and `src/graph.rs` import nothing from `src/cli.rs`, `src/mcp.rs`, `src/lsp.rs`, `src/hooks.rs` or `src/main.rs`, because the core serves every interface. Check: `./scripts/codemap diagnostics --json` reports no boundary violation.
- Several processes write one index at once (two `SessionStart` hooks, a `FileChanged` hook, the MCP server and the CLI). A write that adds to stored values re-reads, inside `Store::write`, the value it started from, because a read made before the transaction can be stale. Check: `cargo test --test cli concurrent_history_updates_count_each_commit_once`.
- The index file name holds `SCHEMA_VERSION` (`src/store.rs`). Raise it when a table or column changes, because an older index is not migrated. An extractor change needs no raise: each `files` row records the size and modification time of the binary that extracted it (`files.extractor`), and a sync by any other binary extracts that row again. Check: `cargo test --test cli another_codemap_binary_extracts_every_file_again`.
- A test returns `Result` and fails with `bail!`. `Cargo.toml` denies `as` conversions, `#[allow]`, `unwrap`, `expect` and the panicking macros, and forbids `unsafe`, in every target. The bench's `main` returns a `Result` instead of using `criterion_main!`, and `build.rs` reports a failure with `cargo::error`.
- Callgrind instruction benchmarks (`benches/instructions.rs`, `.github/workflows/instructions.yml`) must remove `.sqlite3`, `-wal`, and `-shm` files before measuring fresh-index workloads (`sync first`, `history_update full`) so `base` and `head` never compare an empty database against a reused database with freelist/WAL overhead. Before changing `[profile.release]` (`codegen-units`, `lto`) to chase a benchmark regression, confirm whether the identical commit reproduces the same instruction count as both `base` and `head`.
- Hook input and output types come from `schemas/*.schema.json` through `build.rs`. Refresh a schema with `npm run generate` in `schemas/`; write no hook type by hand. Antigravity publishes no hook schema, so `schemas/antigravity-hooks.ts` declares its wire format from the field tables of `antigravity.google/docs/hooks.md`, and `generate:antigravity` turns it into a schema.
