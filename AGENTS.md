# ast-codemap

Use npm in the root and `schemas/`, each with its own lockfile. Preserve concurrent work. Never bypass a gate. Pushing a `v*` tag publishes, so it needs explicit approval. [Publication](.github/RELEASING.md), plugin installation and activation require separate approval.

Area rules: [Rust and schemas](.claude/rules/rust.md), [hooks](.claude/rules/hooks.md), [documentation](.claude/rules/docs.md), [plugins and releases](.claude/rules/release.md). Decisions live in `docs/adr/`. Never add a root `.mcp.json`. Serialize site builds.

## Checks

Format changed files with `npm run format -- <paths>` and edition-matched `rustfmt`, then run what covers the change:

- Rust: `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`
- JS/TS: `npm run lint`, `npm run typecheck`, `npm run check:oxcgen` on Apple Silicon, `npm run test:contracts`
- Python: `npm run check:ruff`, `npm run check:pyright`

Report failures. A subset is not release evidence.

<!-- oxcgen:start -->

## oxcgen Verification Policy

The authoritative JavaScript/TypeScript policy is configured in `.oxlintrc.json` (with optional overrides in `oxcgen.toml`).
Verify edits with `oxcgen verify` or the `oxcgen_*` MCP tools before publishing. Do not silence findings with disable comments or unsafe casts.
<!-- oxcgen:end -->
