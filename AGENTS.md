# ast-codemap

Use npm in the root and `schemas/`, each with its own lockfile. Use pnpm only where declared. Preserve concurrent work, Git hooks and CI gates. [Release requirements](.github/RELEASING.md) remain unmet. Never bypass a missing verifier, hand-push a tag or infer permission to publish, install or activate.

## Before editing

Read the matching rule if not already loaded:

- [Rust and schemas](.claude/rules/rust.md): keep analysis independent of interfaces and shared policy independent of agent wire formats.
- [Hooks](.claude/rules/hooks.md): keep shipped plugins separate from project hooks. Never add a root `.mcp.json`.
- [Documentation](.claude/rules/docs.md): edit sources, not outputs. Serialize site builds; each empties `dist/`.
- [Plugins and releases](.claude/rules/release.md): verify exact revisions, package integrity and workflow ownership.

Preview repeated structural edits with `npx ast-grep`, then apply once. Edit distinct cases individually. Keep rationale in `docs/adr/`. Preserve budgeted doc comments for `clap`, `schemars` and `examples/`. Keep native lint rules in `.oxlintrc.json`; recheck [remaining restrictions](docs/adr/0016-restricted-syntax.md) on upgrades.

## Checks

Apply `npm run format` and `cargo fmt --all` before checks. In shared trees use `npm run format -- <paths>` and edition-matched `rustfmt` on changed files only.

- Rust: `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`. Repository policy: `npm run check:policy`.
- TypeScript: `npm run lint`, `npm run typecheck`, `npm run check:oxcgen` with the locked Apple Silicon binary. Follow the [platform rules](docs/adr/0003-ci-workflows-and-tests.md).
- Python: `npm run check:ruff` and `npm run check:pyright`. Never skip import integrity checks.

Run each affected consumer’s checks. Report failures and missing coverage. Passing a subset is not release evidence.

<!-- oxcgen:start -->

## oxcgen Verification Policy

The authoritative JavaScript/TypeScript policy is configured in `.oxlintrc.json` (with optional overrides in `oxcgen.toml`).
Verify edits with `oxcgen verify` or the `oxcgen_*` MCP tools before publishing. Do not silence findings with disable comments or unsafe casts.
<!-- oxcgen:end -->
