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
- Both marketplaces (`.claude-plugin/marketplace.json` and `.agents/plugins/marketplace.json`) use unpinned relative/local paths pointing to their plugin subdirectories (`./claude/ast-codemap` and `{ "source": "local", "path": "./codex/ast-codemap" }`) with no `ref`/`sha` pin commits and no pre-`v0.2` flat-root backwards-compatibility path.
- `release:verify` runs `verifySelfDiagnostics` last, so a finding there does not hide the results of the other gates.
- `pluginIdentity` requires `version`, `repository` and `homepage` in `plugin.json`, although the Agent Plugins schema makes the last two optional. The release, the image generators and the site need them.
- Each generator manifest records the SHA-256 of every data file that its images read (`InputHashes`), so the release check finds an image built from older data. `marketing/assets/manifest.json` must account for 100% of files under `marketing/assets/` (including receipts and the generated LinkedIn carousel PDF), and `verifyMarketingAssetsComplete` fails on any untracked asset.
- `server.json` pins its icon URL to the release tag (`/v<version>/assets/icon.png`) and declares the crates.io `cargo` package (`ast-codemap`) at `<version>`, updated automatically by `release:prepare` / `release:ship` (idempotent on retry) alongside `marketing/**/*.md` release-pin strings. `release.yml` publishes to GitHub Releases, crates.io (Trusted Publishing OIDC), and the Official MCP Registry (`mcp-publisher login github-oidc` after verifying crates.io's rendered README exposes `mcp-name:`). `release:cut` waits in parallel on live crates.io, live Official MCP Registry, `docs.yml` (dispatched by `release.yml`'s `sync-docs`, with fallback `workflow_dispatch` switching `activeSha` to the resolved `dispatchRef` commit SHA), and `ci.yml` on the release `HEAD`, and finishes with `dogfood:sync` (verifying installed Claude Code plugins via `claude plugin list --json` against the generated `ClaudePluginList` schema with exact version equality, Codex marketplaces via `codex plugin marketplace list --json`, and unpinned Hermes plugin installs). `release:verify` runs `npm run types` once upfront, runs `check:hooks` sequentially inside `rustTrack` to prevent Cargo lock contention, runs `shellcheck` on the POSIX launcher/installer, and executes every `npm run` gate in `.github/workflows/ci.yml` (verified by `scripts/release.cases.mts`).
- The launchers (`scripts/codemap` and `scripts/codemap.ps1`) and installers (`scripts/install.sh` and `scripts/install.ps1`) resolve binaries in lockstep order: sibling staged `codemap-bin` (used by headless benchmark staging where `agy` does not forward `CODEMAP_BIN` into plugin hook subprocesses) -> `CODEMAP_BIN` -> workspace `target/release` (rebuilt with `cargo build --release --locked` when inputs change) -> `$PATH` -> `$DATA_DIR/bin/v$VER` -> SHA-256 verified release download. They fail closed when `HOME`/`XDG_DATA_HOME`/`CODEMAP_INSTALL_DIR` are unset (never falling back to `/tmp`), stage atomic binary replacements on the target filesystem (`mktemp` inside the destination dir on POSIX; GUID temp dir + named `System.Threading.Mutex` on Windows), avoid `wget --header="Authorization: ..."` across redirects and `cmd.exe /c` shell interpolation, preserve TLS protocols with `-bor` and detect `OSArchitecture` on Windows, parse JSON structurally (`jq` -> POSIX `awk` on POSIX; `ConvertFrom-Json` on PowerShell), scope `Cargo.toml` version reads to `[package]`, and send all download/build output to stderr so MCP stdio and hook stdout carry only JSON.
- Unlike Codex `hooks.json` (`commandWindows`), Claude Code `plugin.json`/`hooks.json`, Codex `mcp.json`, Antigravity `mcp_config.json`/`hooks.json`, and Hermes `mcp.json` expose only one POSIX `"command"` string upstream; Windows users run prebuilt `codemap.exe` via `install.ps1`, standalone MCP (`"command": "codemap"`), or Codex `commandWindows`.
- A plugin folder holds no `Cargo.toml`, so its launcher never builds. Without a release binary, it stops with a message that names the release.
- In a source checkout, the launcher rebuilds `target/release/codemap` when an input of a release build changed: the manifests, `build.rs` and what it reads (`schemas/package.json`, top-level `schemas/*.schema.json`, and `schemas/manifests/`), and `src/`.
