# Releasing `ast-codemap`

A release executes end-to-end in a single step through either of two equivalent paths—both driven by `scripts/release.mts` (run through `oxnode`) and `.github/workflows/release.yml`:

- **Direct on `master` (recommended):** `npm run release:ship -- X.Y.Z` prepares, commits, verifies cleanly, atomically pushes `master` + `refs/tags/vX.Y.Z`, verifies GitHub Releases, crates.io, the Official MCP Registry and `docs.yml`, and runs `dogfood:sync`.
- **Release PR merge on `master`:** Prepare with `npm run release:prepare -- X.Y.Z` on a PR branch and merge the PR to `master`. Because `.github/workflows/release.yml` triggers on `push: branches: [master]` touching `Cargo.toml` or `plugin.json`, merging the release PR automatically runs `preflight`, `test`, and both macOS `build` + smoke-test jobs, creates the annotated `vX.Y.Z` tag via the GitHub Git Data API (`GITHUB_TOKEN`, non-recursive) only after every build and test passes, publishes to GitHub Releases, crates.io (OIDC), and the Official MCP Registry (OIDC), and dispatches `docs.yml` and `installers.yml`. Running `npm run release:cut` after fast-forwarding `master` attaches idempotently to that active or completed `push: master` run (no duplicate tag push or workflow dispatch), verifies every published surface, and finishes with `dogfood:sync`. Any directive to merge or ship a release runs the full pipeline end-to-end through verified publication and `dogfood:sync` without stopping after the PR merge.

`release:verify` runs independent Rust, JS/TS, plugin, workflow, and docs gates in parallel locally. Prepare the version bump before the final PR push so the code and release metadata share one CI run. CI (`.github/workflows/ci.yml`) runs on pull requests and manual dispatch, not again on merge. The required checks apply to the current PR revision. The release workflow independently tests the pinned release commit. The CI gates include the Rust checks on macOS, `cargo check` with the `rust-version` that `Cargo.toml` declares, `npm run check:repository` (the repository-file gates of `release:verify`, with the Claude Code validators from the Agent SDK's pinned binary), the docs gates, and `npm run check:diagnostics`.

`npm run check:package` is the package check for both CI and `release:verify`. It runs `cargo package` in `target/publish-verify`, verifies all five notices in the fresh archive, then runs the locked publish dry run in the same isolated target. The dry run alone does not produce the final archive.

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

If a release failed before creating its tag, merging a fix to `.github/workflows/release.yml` into `master` automatically retries the same version at the new commit. Watch that run before taking further action. Do not bump the version or push a tag by hand.

If an unpublished tag already exists, fix the failure on `master` and run `npm run release:cut -- --retag-unpublished`: it refuses if crates.io, GitHub Releases, or the Official MCP Registry already hold the version, and otherwise cancels stale runs and deletes the unpublished tag, local and remote, before it verifies. `release:cut` requires a clean `master`. If an auto-triggered `push: master` (or tag) `release.yml` run is already active or completed for `HEAD`, `release:cut` attaches idempotently (`sha: HEAD`, `minCreatedAtMs: 0`) without pushing a duplicate tag or dispatching a second run, then fetches tags from `origin`. Otherwise it runs `release:verify` unless a fresh clean stamp (`head_sha` + `tree_sha`) for `HEAD` exists, creates the annotated tag `vX.Y.Z`, and pushes `master` and `refs/tags/vX.Y.Z` in one atomic push (`git push --atomic`). In both paths it ignores skipped no-op `push: master` runs (requiring the `Publish GitHub Release` job to succeed), checks that the GitHub Release assets are exactly the archives `SHA256SUMS` lists plus `SHA256SUMS`, and in parallel verifies live `crates.io` HTTP 200, live Official MCP Registry HTTP 200 and `docs.yml`. It does not dispatch the PR checks again. It then runs `dogfood:sync` to update the local `codemap` binary and installed Claude Code, Codex, Antigravity, and Hermes plugins to the newly published release and latest published `oxcgen`.

`release.yml` triggers on `push` to `master` (filtered on `Cargo.toml`, `plugin.json` and `.github/workflows/release.yml`), `push` to `v*` tags, and `workflow_dispatch`, serialized under `concurrency: group: release` (`cancel-in-progress: false`). In `preflight`, it verifies `Cargo.toml` `[package].version` matches `plugin.json` `.version` (and matches `v<version>` on tag/dispatch runs) and skips downstream jobs cleanly (`should_run=false`) when a `master` push's `v<version>` tag already exists on `origin`. When `should_run=true`, it runs `cargo fmt`, `cargo clippy --workspace`, `cargo test --workspace`, `npm run check:repository`, and both macOS release builds + archive smoke tests with `restore-cache: false`. Only after every test and build succeeds does `release` create the annotated `v<version>` tag via GitHub's Git Data API (idempotent when `create_tag=true`, failing closed if the tag points to another commit) and publish the GitHub Release, followed by crates.io (Trusted Publishing OIDC) and the Official MCP Registry (`mcp-publisher login github-oidc` + `publish` after waiting for crates.io's rendered README to expose `mcp-name:`); a `workflow_dispatch` without `inputs.tag` stays build-only.

> **Docs-before-binaries guard:** on a push, `docs.yml` defers the Pages deploy while the version in `plugin.json` has no published GitHub Release (HTTP 404), and fails on any other answer; `release.yml`'s `sync-docs` job dispatches `docs.yml` and `installers.yml` on `master` after GitHub Releases, crates.io, and the Official MCP Registry succeed.
