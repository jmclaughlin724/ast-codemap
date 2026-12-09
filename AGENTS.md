# ast-codemap

`ast-codemap` is a Rust binary, `codemap`, that indexes a git work tree into SQLite and serves the index to coding agents through a CLI, an MCP stdio server and lifecycle hooks. The TypeScript in this repository is the docs site, the release script and the benchmarks.

## Checks

- Rust: `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. One integration test: `cargo test --test cli <test_name>`.
- TypeScript and docs: `npm run lint`, `npm run typecheck`, `npm run format:check`.
- Release: `npm run release:prepare -- <X.Y.Z>`, `npm run release:verify`, `npm run release:cut`. A release is cut only with `release:cut`, because a hand-pushed tag skips its checks.

## What the code does not show

- Work on `master`. Push and release only when the user asks (decision, 2026-12-09).
- `docs/_generated/` is written by `CODEMAP_UPDATE_DOCS=1 cargo test --test cli docs_reference_is_current`. Edit the Rust owner, not the generated file.
- `antigravity/ast-codemap/` holds copies of `scripts/codemap`, `scripts/codemap.ps1`, the skill and the logo. `release:prepare` writes them; edit the originals.
- `.mcp.json` is the plugin's server entry. Claude Code also reads it as project configuration in this repository, where `${CLAUDE_PLUGIN_ROOT}` is unset, so the project-scope `ast-codemap` server does not start here. The installed plugin's server does.
- The index file name holds `SCHEMA_VERSION` (`src/store.rs`). Raise it when a table or column changes, because an older index is not migrated.

## Rust source

- `src/lang/**`, `src/resolve/**`, `src/store.rs` and `src/graph.rs` import nothing from `src/cli.rs`, `src/mcp.rs`, `src/hooks.rs` or `src/main.rs`, because the core serves every interface. Check: `./scripts/codemap diagnostics --json` reports no boundary violation.
- Several processes write one index at once (two `SessionStart` hooks, a `FileChanged` hook, the MCP server and the CLI). A write that adds to stored values re-reads, inside `Store::write`, the value it started from, because a read made before the transaction can be stale. Check: `cargo test --test cli concurrent_history_updates_count_each_commit_once`.
- A test returns `Result` and fails with `bail!`. `Cargo.toml` denies `as` conversions and `#[allow]`, and forbids `unsafe`.
- Hook input and output types come from `schemas/*.schema.json` through `build.rs`. Refresh a schema with `npm run generate` in `schemas/`; write no hook type by hand.

## Release and workflows

- Run `cargo publish --dry-run` with `--target-dir target/publish-verify`. In the shared `target` directory the dry-run takes the work tree's debug units, and cargo then calls them fresh after a source edit, so `cargo test` runs an old binary.
- Pin every workflow action by commit SHA. A step that cannot do its job exits nonzero. Pass a workflow input to a shell step through `env:`.
- `scripts/codemap` and `scripts/codemap.ps1` resolve the binary in the same order and read the version from `Cargo.toml` first, then `plugin.json`. Change both together.
- A push is the only test of a workflow. Say so in the report when a workflow changed and nothing was pushed.

## Docs

- A page claims only what the engine does. Before you write that a language, edge kind or directive is supported, find the code that produces it, because a resolver arm with no producer is not support. Check: `cargo test --test cli docs_`.
- Include generated text with `<include>./_generated/<file></include>` instead of copying it into a page.
