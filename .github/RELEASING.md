# Releasing `ast-codemap`

All releases follow a deterministic three-command pipeline implemented in `scripts/release.mts` (executed via `oxnode`) and enforced by CI (`tests/cli.rs` + `.github/workflows/{ci,docs,release}.yml`).

## 1. Author changelog notes

Create `docs/changelog/vX-Y-Z.mdx` with a `70..=155`-character frontmatter `description` and `changelog.version: X.Y.Z`.

## 2. Prepare & verify locally

```bash
npm run release:prepare -- X.Y.Z
```

This single command atomically:

1. Validates `docs/changelog/vX-Y-Z.mdx` frontmatter and description length.
2. Syncs `X.Y.Z` across `Cargo.toml`, `plugin.json`, `server.json`, `.claude-plugin/plugin.json`, `.claude-plugin/marketplace.json`, and `antigravity/ast-codemap/plugin.json`.
3. Runs `CODEMAP_UPDATE_DOCS=1 cargo test --test cli docs_reference_is_current` to update `Cargo.lock` and `docs/_generated/*`.
4. Regenerates all three Open Graph PNG cards and the marketing assets, stamping `public/og/manifest.json` and `marketing/assets/manifest.json` (`version` + `benchmarks_sha256`).
5. Runs the full verification suite (zero-`.mjs` check, `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `cargo build --release --locked`, `./scripts/codemap --version`, `./scripts/codemap diagnostics --json`, `cargo run --release --example agent_vs_codemap`, `cargo publish --dry-run`, `oxfmt --check`, `oxlint --type-aware --type-check`, `tsrs -p . --noEmit`, upstream-schema validation of `plugin.json`, `mcp.json`, `server.json` and `antigravity/ast-codemap/plugin.json`, `claude plugin validate --strict --profile directory .`, `claude plugin validate --strict .claude-plugin/marketplace.json`, `agy plugin validate antigravity/ast-codemap --strict`, and `blume doctor/check/validate/build/audit`).

## 3. Commit and cut the release

Commit the prepared changes to `master` (making sure `git status --porcelain` is empty), then run:

```bash
npm run release:cut
```

`release:cut` enforces a clean `master` work tree, verifies `HEAD`, pushes `master` first, creates and pushes annotated tag `vX.Y.Z` in a separate single-ref push, watches `Release binaries` (auto-healing via `workflow_dispatch --ref master -f tag=vX.Y.Z` if a push webhook drops or orphans), verifies all **7 GitHub Release assets** (6 platform archives + `SHA256SUMS`) and **`crates.io` HTTP 200**, and confirms `Deploy docs to Pages` and `CI` complete green.

> **Docs-before-binaries guard:** `docs.yml` automatically defers `push` Pages deploys when `Cargo.toml`'s version does not yet have a published GitHub Release; `release.yml`'s `sync-docs` job dispatches `docs.yml` on `master` immediately after `Publish GitHub Release` and `Publish to crates.io` succeed.
