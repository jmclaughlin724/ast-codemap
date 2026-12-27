---
name: release
description: Manual workflow — invoke only when explicitly requested by the user. Cut, verify, or recover an ast-codemap release across GitHub Releases, crates.io, the Official MCP Registry, Homebrew, and GitHub Pages.
---

# Release ast-codemap

Follow the canonical [release contract](../../../.github/RELEASING.md). Pushing a `v*` tag publishes live artifacts and requires explicit user authorization.

## 1. Version & Changelog Preparation

- Compare the published Rust API, CLI behavior, and MCP schemas separately against the previous release under [Cargo SemVer compatibility](https://doc.rust-lang.org/cargo/reference/semver.html).
- Add or finalize `docs/changelog/vX-Y-Z.mdx` (non-draft, `changelog.version: X.Y.Z`, 70–155 char `description`).
- Keep `Cargo.toml`, `Cargo.lock`, `fuzz/Cargo.lock`, `plugin.json`, all four packaged plugins (`claude/`, `codex/`, `antigravity/`, `hermes/`), `server.json`, and README/marketing pins consistent. Leave `.claude-plugin/marketplace.json`, `.agents/plugins/marketplace.json`, and `Formula/ast-codemap.rb` on the previous release so `install-pins.yml` updates them after publication.

## 2. Clean-Commit Pre-Tag Verification

Run on the clean committed revision (never rely on staged sources alone):

- All project gates in `AGENTS.md#checks`, plus `npm run check:hooks`, `cargo package --list --locked` (verify all five notices), and `cargo publish --dry-run --locked`.
- Strict plugin checks when installed: `claude plugin validate --strict --profile directory claude/ast-codemap`, `agy plugin validate antigravity/ast-codemap --strict`, `hermes plugins validate hermes/ast-codemap`, `hermes plugins doctor hermes/ast-codemap --ci`. Report missing CLIs separately without installing them.
- Obtain explicit authorization before running `mcp-publisher validate` (it sends `server.json` to the registry).
- Fresh docs build and site checks (`npm run doctor && npm run validate && npm run check -- --isolated`, then `npm run build && npm run audit && npm run check:html` and Playwright a11y).
- Dispatch `gh workflow run release.yml` for a dry run on `master` (tests both macOS archives without publishing).

## 3. Tag Publication & Post-Release Verification

- Confirm the `Release tags` ruleset and `release` environment constraints on the target `master` commit. Once authorized, run `git tag vX.Y.Z && git push origin vX.Y.Z`.
- Monitor downstream `docs.yml` and `install-pins.yml` runs linked from the release summary. Open the resulting `install-pins` PR, approve held `GITHUB_TOKEN` workflow runs if required, verify both installer jobs pass, and confirm the pins PR merges.
- Verify both release archives with `SHA256SUMS` and `gh attestation verify`, plus live crates.io, Official MCP Registry, Homebrew formula, and docs site state.

## 4. Recover an Interrupted Publication

- Inspect the original run's commit, tag, archive digests, published destinations, and downstream runs before retrying.
- Rerun only the first safe missing job (or dispatch only the missing downstream workflow on `master` with the original `release_tag`, `release_sha`, `release_run_id`, and `release_attempt`). Never move a published tag; code fixes require a new version.
