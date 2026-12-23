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

# Rust

[`.codemap.toml`](../../.codemap.toml) owns import boundaries. Verify complete coverage with `cargo run --locked --bin codemap -- diagnostics --json`.

- **Analysis:** `src/lang/**`, `src/resolve/**`, `src/store.rs` and `src/graph.rs` must not import `src/cli.rs`, `src/mcp.rs`, `src/lsp.rs`, `src/hooks.rs`, `src/hooks/**` or `src/main.rs`.
- **Shared hook policy:** `src/hooks/policy.rs`, `src/hooks/write_intent.rs`, `src/hooks/mcp_args.rs` and `src/hooks/shell.rs` must not directly import `src/hooks/claude.rs`, `src/hooks/codex.rs`, `src/hooks/antigravity.rs`, `src/hooks/antigravity_queue.rs` or `src/hooks/hermes.rs`.

## Changes

- Re-read mutable rows inside `Store::write`. Test `concurrent_history_updates_count_each_commit_once`. Raise `SCHEMA_VERSION` in `src/store.rs` for table or column changes. Extractor changes use the executable hash and package version. Test `identical_codemap_binary_copies_reuse_extraction`.
- Generate wire types through `build.rs` from `schemas/*.schema.json`. [ADR-0007](../../docs/adr/0007-generated-types.md) defines what `npm --prefix schemas run generate` covers. Replace the documented Antigravity projection when its upstream schema becomes available. Never hand-write hook types.
- Use `foo.rs` plus `foo/`, not `mod.rs`. Follow [test placement](../../docs/adr/0017-test-placement-and-repository-checks.md): unit tests beside logic, binary cases in `tests/cli/` with shared fixtures, repository checks in `xtask`. Return `Result`; fail with `bail!`. Report build failures with `cargo::error`. Respect [workspace lints](../../Cargo.toml) and `npm run check:comments`.
- Compare Criterion runs on the same Mac with separate corpora. Reproduce regressions before changing release profiles.
