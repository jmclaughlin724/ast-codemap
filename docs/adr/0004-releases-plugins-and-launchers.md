# ADR-0004: Releases, plugin folders and launchers

## Status

Accepted, 2026-12-11. The former root release automation, launcher and standalone installer have been retired. [The release contract](../../.github/RELEASING.md) sets the current conditions.

## Code

`.github/workflows/release.yml`, `tests/cli/launcher.rs`, `claude/ast-codemap/scripts/codemap`, `codex/ast-codemap/scripts/codemap`, `antigravity/ast-codemap/scripts/codemap`, `hermes/ast-codemap/scripts/codemap`

## Context

[The release rules](../../.claude/rules/release.md) cover the plugin folders, marketplace paths, isolated package target and Hermes subdirectory install. [The release contract](../../.github/RELEASING.md) records the required checks and publication constraints. The decisions below explain why individual checks cannot replace the retired automation.

## Decisions

- The Claude Code plugin manifest (`claude/ast-codemap/.claude-plugin/plugin.json`) holds the plugin's only version, because Claude Code reads it before the version of the marketplace entry (Claude Code plugin docs, `plugins/loading.md`, "How Claude Code computes the version").
- The root `mcp.json` points at `claude/ast-codemap/scripts/codemap`. Packaged MCP commands resolve inside their own plugin directories instead. Compare `antigravity/ast-codemap/mcp_config.json` with the `mcpServers` in `codex/ast-codemap/mcp.json` as JSON values after removing each server's `type`, because formatting can differ.
- Both marketplaces (`.claude-plugin/marketplace.json` and `.agents/plugins/marketplace.json`) use unpinned relative/local paths pointing to their plugin subdirectories (`./claude/ast-codemap` and `{ "source": "local", "path": "./codex/ast-codemap" }`) with no `ref`/`sha` pin commits and no pre-`v0.2` flat-root backwards-compatibility path.
- Require `version`, `repository` and `homepage` in `plugin.json`, although the Agent Plugins schema makes the last two optional. The release, the images and the site need them. `server.json` pins its icon URL to the release tag (`/v<version>/assets/icon.png`) and declares the crates.io `cargo` package (`ast-codemap`) at the same version.
- Publication is a separate, explicit decision: no merge or tag push starts it. Verify installed plugin versions against the release separately: Claude Code plugin list, Codex marketplaces, Antigravity plugin list and Hermes release commits.
- Each macOS plugin launcher checks the platform and manifest version. By default it selects an explicit `CODEMAP_BIN`, a staged sibling `codemap-bin`, a matching `codemap` on `PATH`, the versioned cache, then a SHA-256-verified release download. Concurrent cold starts share a version-specific lock and recheck the cache. The lock wait and curl transfers share a 12-second budget. Downloads must never fall back to a shared `/tmp` cache or forward `wget` authorization headers across redirects. Stage replacements on the destination filesystem and keep diagnostics off protocol stdout.
- A packaged plugin has no `Cargo.toml`, so it never builds. If no binary is available, the launcher names the expected release. Claude Code [loads a local relative plugin in place](https://code.claude.com/docs/en/plugins/loading#in-place-and-copied-plugins), independently of Cargo. [Local activation](../../.github/RELEASING.md#local-claude-code-development) checks the candidate against the current locked build and exercises the launcher before replacing the `codemap-bin` link. Each launch resolves the link once and checks the digest in the target name. Previous targets stay available to concurrent readers. Activation does not restart a running server.
- For a trusted development checkout, `activate-claude --watch` uses [native FSEvents](https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/UsingtheFSEventsFramework/UsingtheFSEventsFramework.html) instead of [polling with a timer](https://developer.apple.com/library/archive/documentation/Performance/Conceptual/power_efficiency_guidelines_osx/Timers.html). Run it in a terminal, not as a LaunchAgent. It subscribes before the initial check, coalesces edits and requests a full `--sync` on dropped events. No lock is held while waiting. Activation outputs are not build inputs.
- Cargo [runs build scripts before compiling the package](https://doc.rust-lang.org/cargo/reference/build-scripts.html), so use its [compiler artifact](https://doc.rust-lang.org/cargo/reference/external-tools.html#json-messages) to locate the finished binary. The receipt beside the Cargo artifact can skip redundant work, never authorize a different selection. A changed selection must pass verification under the same lock as manual activation.
