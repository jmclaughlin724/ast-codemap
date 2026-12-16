# Releasing `ast-codemap`

A release runs in one command (`npm run release:ship -- X.Y.Z`) or three separate commands (`release:prepare`, `release:verify`, `release:cut`), all in `scripts/release.mts` (run through `oxnode`). `release:verify` runs independent Rust, JS/TS, plugin, workflow, and docs gates in parallel locally. CI (`.github/workflows/ci.yml`) runs on each push the same gates through the same commands, except `agy plugin validate` and live `mcp-publisher validate` (which `release.yml` runs on the release ref): the Rust checks on three systems, `cargo check` with the `rust-version` that `Cargo.toml` declares, `npm run check:repository` (the repository-file gates of `release:verify`, with the Claude Code validators from the Agent SDK's pinned binary), the docs gates, and `npm run check:diagnostics`.

## 1. Author changelog notes

Create `docs/changelog/vX-Y-Z.mdx` with a `70..=155`-character frontmatter `description` and `changelog.version: X.Y.Z`.

## 2. Ship in one command (recommended)

```bash
npm run release:ship -- X.Y.Z
```

`release:ship` requires `master` with no uncommitted changes outside `docs/changelog/vX-Y-Z.mdx`, runs the preparation steps below, commits `chore(release): prepare vX.Y.Z`, and invokes `release:cut` to run the full clean-tree verification once and publish everything end-to-end.

## 3. Or run prepare, commit, and cut separately

```bash
npm run release:prepare -- X.Y.Z
```

This command:

1. Checks that `docs/changelog/vX-Y-Z.mdx` exists; `cargo test` and `blume audit` validate its frontmatter.
2. Writes `X.Y.Z` into `Cargo.toml`, `plugin.json`, `server.json` (including icon tag and Cargo package version), `codex/ast-codemap/plugin.json`, `antigravity/ast-codemap/plugin.json` and `claude/ast-codemap/.claude-plugin/plugin.json`, and updates `marketing/**/*.md` release-pin strings.
3. Copies the root originals into each agent's plugin folder, from the `PLUGIN_COPIES` list in `scripts/release.mts`.
4. Runs `cargo update --workspace`, `cargo update --manifest-path fuzz/Cargo.toml --workspace`, `CODEMAP_UPDATE_DOCS=1 cargo test --lib --locked -- docs_`, and `CODEMAP_UPDATE_DOCS=1 cargo test -p xtask --locked -- docs_reference_is_current` to update both lockfiles and `docs/_generated/*`. It runs no paid LLM benchmark: `verifyBenchmarks` checks schema, corpus, semver ordering, token arithmetic, and disclosure integrity of the committed snapshot, while `npm run check:benchmarks:fresh` (`verifyFreshBenchmarks`) enforces strict current-version completeness whenever `npm run bench:agents` writes a fresh full capture.
5. Regenerates TypeScript schema types, Open Graph cards, and marketing assets (skipping image re-renders when input hashes are unchanged unless `--force` is passed). Their manifests (`public/og/manifest.json`, `marketing/assets/manifest.json`) record the SHA-256 of each input file (`benchmarks_sha256`, `visual_widgets_sha256`, `oracle_sha256`, and `config_sha256`).
6. Skips redundant dirty verification by default (pass `--verify` to run `release:verify -- --allow-dirty` immediately), because `release:cut` runs `release:verify` once on the clean commit across parallel tracks: repository/manifest/marketing/benchmark checks, Rust fmt/clippy `--workspace`/test `--workspace`/MSRV/machete/deny/release build/publish dry-run, `oxfmt --check`, `oxlint`, `tsrs`, `check:deps` (`oxcgen inspect`), `check:comments`, `check:restricted-syntax`, `check:schemas`, `check:hooks`, `check:oracles`, `check:scripts`, `check:evals`, `check:mcp-inspector`, `claude plugin validate --strict` (directory + marketplace), `agy plugin validate --strict`, `mcp-publisher validate`, `actionlint`, `zizmor --persona pedantic`, `shellcheck`, `blume doctor/check/validate/build/audit`, `check:html`, `check:docs-a11y`, and last `verifySelfDiagnostics`.

Commit the prepared changes to `master` (so `git status --porcelain` is empty), then run:

```bash
npm run release:cut
```

When a release run failed before anything was published, fix it on `master` and run `npm run release:cut -- --retag-unpublished`: it refuses if crates.io, GitHub Releases, or the Official MCP Registry already hold the version, and otherwise deletes the unpublished tag, local and remote, before it verifies. `release:cut` requires a clean `master`, runs `release:verify` unless a fresh clean stamp (`head_sha` + `tree_sha`) for `HEAD` exists, creates the annotated tag `vX.Y.Z`, and pushes `master` and `refs/tags/vX.Y.Z` in one atomic push (`git push --atomic`). It follows `release.yml` (dispatching it through the GitHub API if no run starts), checks that the GitHub Release assets are exactly the archives `SHA256SUMS` lists plus `SHA256SUMS`, and in parallel verifies live `crates.io` HTTP 200, live Official MCP Registry HTTP 200, `docs.yml`, and `ci.yml` on `HEAD` (reusing an already-passing or active `push: master` CI run for `HEAD`), then runs `dogfood:sync` to update the local `codemap` binary and installed Claude Code, Codex, Antigravity, and Hermes plugins to the newly published release and latest published `oxcgen`.

`release.yml` runs `cargo fmt`, `cargo clippy --workspace`, `cargo test --workspace`, and `npm run check:repository` on the release ref before it publishes anything, and publishes the GitHub Release, the crates.io crate (via crates.io Trusted Publishing OIDC), and the Official MCP Registry entry (`mcp-publisher login github-oidc` + `publish` after waiting for crates.io's rendered README to expose `mcp-name:`) only for a tag; a dispatch without a tag only builds.

> **Docs-before-binaries guard:** on a push, `docs.yml` defers the Pages deploy while the version in `plugin.json` has no published GitHub Release (HTTP 404), and fails on any other answer; `release.yml`'s `sync-docs` job dispatches `docs.yml` and `installers.yml` on `master` after GitHub Releases, crates.io, and the Official MCP Registry succeed.
