# ast-codemap

Use `npm` in the root and `schemas/`, each with its own `package-lock.json`. Preserve concurrent work and shared build caches. Never bypass a gate, add a root `.mcp.json`, or run concurrent site builds. Pushing a `v*` tag publishes, so do it only for a requested [release](.github/RELEASING.md) (`/release`).

Area rules: [Rust and schemas](.claude/rules/rust.md), [hooks](.claude/rules/hooks.md), [documentation](.claude/rules/docs.md), [plugins and releases](.claude/rules/release.md). Decisions live in `docs/adr/`.

For moves and removals, [check selection coverage](skills/ast-codemap/SKILL.md#pick-the-tool-by-question) and migrate the owner, callers, tests, and policy selectors together. Follow [test placement](docs/adr/0017-test-placement-and-repository-checks.md#decisions).

## Checks

Format changed files with `npm run format -- <paths>` and edition-matched `rustfmt`, then run every gate covering the change:

- Rust & repo policy: `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` (`npm run check:policy` runs `xtask`)
- JS/TS, schemas & hooks: `npm run lint`, `npm run typecheck`, `npm run check:oxcgen` on Apple Silicon, `npm run test:contracts`, `npm run check:hooks`
- Docs site: `npm run doctor`, `npm run validate`, `npm run check -- --isolated`
- Python: `npm run check:ruff`, `npm run check:pyright`
- Shell: `npm run check:shell`

Report failures. A subset is not release evidence.

<!-- oxcgen:start -->

JS/TS policy lives in `.oxlintrc.json` (with optional overrides in `oxcgen.toml`); verify edits via `oxcgen verify` or `oxcgen_*` MCP tools without disable comments or unsafe casts.
<!-- oxcgen:end -->
