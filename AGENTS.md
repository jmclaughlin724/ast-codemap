# ast-codemap

Use npm in the root and `schemas/`, each with its own lockfile. Preserve concurrent work. Never bypass a gate. Pushing a `v*` tag publishes, so do it only for a requested [release](.github/RELEASING.md).

Area rules: [Rust and schemas](.claude/rules/rust.md), [hooks](.claude/rules/hooks.md), [documentation](.claude/rules/docs.md), [plugins and releases](.claude/rules/release.md). Decisions live in `docs/adr/`. Never add a root `.mcp.json`. Serialize site builds.

For moves and removals, [check selection coverage](skills/ast-codemap/SKILL.md#pick-the-tool-by-question) and migrate the owner, callers, tests and policy selectors together. Follow [test placement](docs/adr/0017-test-placement-and-repository-checks.md#decisions).

## Checks

Format changed files with `npm run format -- <paths>` and edition-matched `rustfmt`, then run what covers the change:

- Rust: `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`
- JS/TS: `npm run lint`, `npm run typecheck`, `npm run check:oxcgen` on Apple Silicon, `npm run test:contracts`
- Python: `npm run check:ruff`, `npm run check:pyright`
- Shell: `npm run check:shell`

Report failures. A subset is not release evidence.

<!-- oxcgen:start -->

## oxcgen Verification Policy

The authoritative JavaScript/TypeScript policy is configured in `.oxlintrc.json` (with optional overrides in `oxcgen.toml`).
Verify edits with `oxcgen verify` or the `oxcgen_*` MCP tools before publishing. Do not silence findings with disable comments or unsafe casts.
<!-- oxcgen:end -->
