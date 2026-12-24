# ADR-0004: Releases, plugin folders and launchers

## Status

Accepted, 2026-12-11. The former root release automation, launcher and standalone installer have been retired. [The release contract](../../.github/RELEASING.md) sets the current conditions.

## Code

`.github/workflows/release.yml`, `.github/workflows/install-pins.yml`, `.claude-plugin/marketplace.json`, `.agents/plugins/marketplace.json`, `tests/cli/launcher.rs`, `claude/ast-codemap/scripts/codemap`, `codex/ast-codemap/scripts/codemap`, `antigravity/ast-codemap/scripts/codemap`, `hermes/ast-codemap/scripts/codemap`

## Context

[The release rules](../../.claude/rules/release.md) cover the plugin folders, marketplace paths, isolated package target and Hermes subdirectory install. [The release contract](../../.github/RELEASING.md) records the required checks and publication constraints. The decisions below explain why individual checks cannot replace the retired automation.

## Decisions

- The Claude Code plugin manifest (`claude/ast-codemap/.claude-plugin/plugin.json`) holds the plugin's only version, because Claude Code reads it before the version of the marketplace entry (Claude Code plugin docs, `plugins/loading.md`, "How Claude Code computes the version").
- The root `mcp.json` points at `claude/ast-codemap/scripts/codemap`. Packaged MCP commands resolve inside their own plugin directories instead. Compare `antigravity/ast-codemap/mcp_config.json` with the `mcpServers` in `codex/ast-codemap/mcp.json` as JSON values after removing each server's `type`, because formatting can differ.
- Both marketplaces (`.claude-plugin/marketplace.json` and `.agents/plugins/marketplace.json`) use a `git-subdir` source with the `ref` and `sha` of the latest published release. Until v0.5.7 they used relative paths, so merging a version bump installed a plugin whose binary did not exist yet, and its fail-closed hooks blocked edits. Claude Code suggests relative paths for a plugin in the marketplace’s own repository but [documents `ref` and `sha` for holding users on a version](https://code.claude.com/docs/en/plugins/host-marketplace#hold-users-on-one-version), which relative paths do not support. [Codex](https://developers.openai.com/plugins/build/plugins) accepts the same source.
- `install-pins.yml` moves both pins and the Homebrew formula in one pull request after publication. Anthropic’s [`bump-plugin-shas`](https://github.com/anthropics/claude-plugins-community/tree/main/.github/actions/bump-plugin-shas) action writes only the Claude `sha`, and `brew bump-formula-pr` updates only the URL for the architecture it runs on.
- Antigravity installs from a clone of the release tag. Hermes installs with `--ref`, which accepts only a full commit SHA, so the documented command resolves the tag.
- Require `version`, `repository` and `homepage` in `plugin.json`, although the Agent Plugins schema makes the last two optional. The release, the images and the site need them. `server.json` pins its icon URL to the release tag (`/v<version>/assets/icon.png`) and declares the crates.io `cargo` package (`ast-codemap`) at the same version.
- Only pushing a version tag starts publication. A manual release run stops after testing the archives. Verify installed plugin versions against the release separately: Claude Code plugin list, Codex marketplaces, Antigravity plugin list and Hermes release commits.
- Each macOS plugin launcher checks the platform and manifest version. By default it selects an explicit `CODEMAP_BIN`, a matching `codemap` on `PATH`, the versioned cache, then a SHA-256-verified release download. Concurrent cold starts share a version-specific lock and recheck the cache. The lock wait and curl transfers share a 12-second budget. Downloads must never fall back to a shared `/tmp` cache. Stage replacements on the destination filesystem and keep diagnostics off protocol stdout.
- A packaged plugin has no `Cargo.toml`, so it never builds. If no binary is available, the launcher names the expected release. Claude Code [loads a local relative plugin in place](https://code.claude.com/docs/en/plugins/loading#in-place-and-copied-plugins), independently of Cargo. For [local development](../../.github/RELEASING.md#local-claude-code-development), set `CODEMAP_BIN`.
