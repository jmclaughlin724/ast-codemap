---
trigger: glob
description: Rust boundaries, generated wire types, storage sync, and workspace lints.
globs: "**/src/**, build.rs, **/benches/**, **/examples/**, **/tests/**, **/xtask/**, Cargo.toml, **/schemas/**/*.schema.json, **/schemas/package.json, .codemap.toml"
---

# Rust

- [`.codemap.toml`](../../.codemap.toml) owns import boundaries. Keep analysis independent of interfaces and shared hook policy independent of adapters. `diagnostics` emits a report even when violations exist. After `cargo build --locked --bin codemap`, verify the selected executable and run `CODEMAP_BIN="$PWD/target/debug/codemap" node --test tests/diagnostics.cases.mts` using the [schema-backed assertions](../../tests/diagnostics.cases.mts).
- For discovery, synchronization and recovery, follow [ADR-0008](../../docs/adr/0008-index-storage-and-sync.md#decisions). Validate external inputs at publication and re-read mutable rows inside `Store::write`. Raise `SCHEMA_VERSION` for table or column changes. When persisted hook evidence changes, exercise [delivery and replay](hooks.md#shipped-plugins) across rebuilds and restart.
- Before moving publicly reachable declarations, apply the [release compatibility policy](release.md#plugins-and-release). When splitting a module into child files, preflight parent removals, new submodules, and updated callers together via `check_edits` (`proposed_files`), and update `.codemap.toml` `/**` boundary globs first.
- Generate [wire types](../../docs/adr/0007-generated-types.md) through `build.rs`, never by hand.
- Follow [test placement](../../docs/adr/0017-test-placement-and-repository-checks.md) and [workspace lints](../../Cargo.toml). `cargo test -p xtask --locked` checks comment and syntax policy.
