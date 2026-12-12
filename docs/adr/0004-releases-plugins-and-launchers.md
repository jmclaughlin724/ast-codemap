# ADR-0004: Releases, plugin folders and launchers

## Status

Accepted, 2026-12-11.

## Code

`scripts/release.mts`, `scripts/validators.mts`, `scripts/report-types.ts`, `scripts/codemap`, `scripts/codemap.ps1`

## Context

[`.claude/rules/release.md`](../../.claude/rules/release.md) owns the plugin folders and their copies, the marketplace pins, the launcher's resolution order, the `cargo publish --dry-run` target directory and the Hermes subdirectory install. [`.github/RELEASING.md`](../../.github/RELEASING.md) owns the release steps. This record holds the other release decisions.

## Decisions

- The Claude Code plugin manifest (`claude/ast-codemap/.claude-plugin/plugin.json`) holds the plugin's only version, because Claude Code reads it before the version of the marketplace entry (Claude Code plugin docs, `plugins/loading.md`, "How Claude Code computes the version").
- `check-plugin-copies` compares `antigravity/ast-codemap/mcp_config.json` with `mcp.json` as JSON values, because `oxfmt` lays the written file out after `release:prepare`.
- A marketplace pin for a release from before the plugin folders keeps the plugin at the repository root (`pinnedMarketplaces`).
- `release:verify` runs `verifySelfDiagnostics` last, so a finding there does not hide the results of the other gates.
- `pluginIdentity` requires `version`, `repository` and `homepage` in `plugin.json`, although the Agent Plugins schema makes the last two optional. The release, the image generators and the site need them.
- Each generator manifest records the SHA-256 of every data file that its images read (`InputHashes`), so the release check finds an image built from older data. `marketing/assets/manifest.json` must account for 100% of files under `marketing/assets/` (including receipts and the generated LinkedIn carousel PDF), and `verifyMarketingAssetsComplete` fails on any untracked asset.
- `server.json` pins its icon URL to the release tag (`/v<version>/assets/icon.png`), updated automatically by `release:prepare`. `release:cut` captures the post-pin `HEAD` SHA after pushing the marketplace-pin commit and waits on that SHA for `ci.yml` and `docs.yml`, while waiting on the pre-pin tag SHA for `release.yml`. `scripts/release.cases.mts` enforces that `release:verify` runs every `npm run` gate in `.github/workflows/ci.yml`.
- The launchers (`scripts/codemap` and `scripts/codemap.ps1`) resolve binaries in lockstep order: `CODEMAP_BIN` -> workspace `target/release` (rebuilt with `cargo build --release --locked` when inputs change) -> `$PATH` -> `$DATA_DIR/bin/v$VER` -> SHA-256 verified release download. They parse JSON structurally, scope `Cargo.toml` version reads to `[package]`, and send all download/build output to stderr so MCP stdio and hook stdout carry only JSON.
- Unlike Codex `hooks.json` (`commandWindows`), Claude Code `plugin.json`/`hooks.json`, Codex `mcp.json`, Antigravity `mcp_config.json`/`hooks.json`, and Hermes `mcp.json` expose only one POSIX `"command"` string upstream; Windows users run prebuilt `codemap.exe` via `install.ps1`, standalone MCP (`"command": "codemap"`), or Codex `commandWindows`.
- A plugin folder holds no `Cargo.toml`, so its launcher never builds. Without a release binary, it stops with a message that names the release.
- In a source checkout, the launcher rebuilds `target/release/codemap` when an input of a release build changed: the manifests, `build.rs` and what it reads (`schemas/package.json` and the top-level `schemas/*.schema.json`), and `src/`.
