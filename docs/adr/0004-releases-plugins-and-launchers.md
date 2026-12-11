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
- Each generator manifest records the SHA-256 of every data file that its images read (`InputHashes`), so the release check finds an image built from older data.
- The launchers send all download and build output to stderr, so MCP stdio and hook stdout carry only JSON.
- A plugin folder holds no `Cargo.toml`, so its launcher never builds. Without a release binary, it stops with a message that names the release.
- In a source checkout, the launcher rebuilds `target/release/codemap` when an input of a release build changed: the manifests, `build.rs` and what it reads (`schemas/package.json` and the top-level `schemas/*.schema.json`), and `src/`.
