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

- [`.codemap.toml`](../../.codemap.toml) owns import boundaries. Keep analysis independent of interfaces and shared hook policy independent of adapters. Verify with `cargo run --locked --bin codemap -- diagnostics --json`.
- Re-read mutable rows inside `Store::write`. Raise `SCHEMA_VERSION` for table or column changes.
- Generate [wire types](../../docs/adr/0007-generated-types.md) through `build.rs`, never by hand.
- Follow [test placement](../../docs/adr/0017-test-placement-and-repository-checks.md) and [workspace lints](../../Cargo.toml). `cargo test -p xtask --locked` checks comment and syntax policy.
