# Releasing `ast-codemap`

A release takes three commands, all in `scripts/release.mts` (run through `oxnode`). `release:verify` runs every gate locally. CI (`.github/workflows/ci.yml`) runs on each push the same gates through the same commands, except `agy plugin validate`, because Antigravity documents no installer for a CI runner: the Rust checks on three systems, `cargo check` with the `rust-version` that `Cargo.toml` declares, `npm run check:repository` (the repository-file gates of `release:verify`, with the Claude Code validators from the Agent SDK's pinned binary), the docs gates, and `npm run check:diagnostics`.

## 1. Author changelog notes

Create `docs/changelog/vX-Y-Z.mdx` with a `70..=155`-character frontmatter `description` and `changelog.version: X.Y.Z`.

## 2. Prepare and verify locally

```bash
npm run release:prepare -- X.Y.Z
```

This command:

1. Checks that `docs/changelog/vX-Y-Z.mdx` exists; `cargo test` and `blume audit` validate its frontmatter.
2. Writes `X.Y.Z` into `Cargo.toml`, `plugin.json`, `server.json`, `codex/ast-codemap/plugin.json`, `antigravity/ast-codemap/plugin.json` and `claude/ast-codemap/.claude-plugin/plugin.json`.
3. Copies the root originals into each agent's plugin folder, from the `PLUGIN_COPIES` list in `scripts/release.mts`.
4. Runs `CODEMAP_UPDATE_DOCS=1 cargo test --test cli docs_reference_is_current` to update `Cargo.lock` and `docs/_generated/*`. It runs no benchmark, because a benchmark runs only when a request names it (`~/.claude/AGENTS.md`, "Scope"): `docs/_generated/visual-widgets.json` changes only through `cargo bench --bench codemap`, then `CODEMAP_WRITE_VISUAL_WIDGETS=1 cargo run --release --example agent_vs_codemap`.
5. Regenerates the Open Graph cards and the marketing assets. Their manifests (`public/og/manifest.json`, `marketing/assets/manifest.json`) record the version and the SHA-256 of each file the generators read: `benchmarks_sha256`, `visual_widgets_sha256` and `oracle_sha256`, and for the marketing assets also `config_sha256` (`.codemap.toml`, whose boundary rule card 07 shows).
6. Runs `release:verify`: the JavaScript-file check, the changelog check, the manifest stamps, the upstream schemas of every manifest, the plugin-folder copies, the marketplace pins, `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `cargo build --release --locked`, `./scripts/codemap --version`, `cargo publish --dry-run`, `oxfmt --check`, `oxlint`, `claude plugin validate --strict --profile directory claude/ast-codemap`, `claude plugin validate --strict .claude-plugin/marketplace.json`, `agy plugin validate antigravity/ast-codemap --strict`, `blume doctor/check/validate/build/audit`, `tsrs`, and last `npm run check:diagnostics`, which fails on every non-empty finding list of `./scripts/codemap diagnostics --json`.

## 3. Commit and cut the release

Commit the prepared changes to `master` (so `git status --porcelain` is empty), then run:

```bash
npm run release:cut
```

When a release run failed before anything was published, fix it on `master` and run `npm run release:cut -- --retag-unpublished`: it refuses if crates.io or GitHub Releases already hold the version, and otherwise deletes the unpublished tag, local and remote, before it verifies, because the marketplace-pin check reads the newest tag in `HEAD`'s history. `release:cut` requires a clean `master`, runs `release:verify` unless a stamp for `HEAD` exists, pushes `master`, then creates and pushes the annotated tag `vX.Y.Z`. It follows `release.yml` (dispatching it through the GitHub API if no run starts), checks that the GitHub Release assets are exactly the archives `SHA256SUMS` lists plus `SHA256SUMS`, then commits both marketplace files pinned to the new tag's commit and pushes `master`. It waits for `crates.io` to return HTTP 200, and follows `docs.yml` and `ci.yml` to success.

`release.yml` runs `cargo clippy` and `cargo test` on the release ref before it publishes anything, and publishes the GitHub Release and the crate only for a tag; a dispatch without a tag only builds. The crate publish authenticates through crates.io Trusted Publishing only, so a failed authentication fails the job.

> **Docs-before-binaries guard:** on a push, `docs.yml` defers the Pages deploy while the version in `plugin.json` has no published GitHub Release (HTTP 404), and fails on any other answer; `release.yml`'s `sync-docs` job dispatches `docs.yml` on `master` after the release and the crate publish succeed.
