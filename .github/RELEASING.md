# Releasing `ast-codemap`

Release requires explicit authorization, a clean revision and passing checks on that revision.

## Changelog and version consistency

Use `docs/changelog/vX-Y-Z.mdx` with a 70–155 character `description` and `changelog.version: X.Y.Z`. If tagged, draft the next version. The active version requires a non-draft entry.

Keep `Cargo.toml`, both Cargo locks, `plugin.json`, four packaged plugins, `server.json` and marketing pins consistent. Neither marketplace may pin a `ref` or `sha`.

## Local Claude Code development

Confirm `readFromFolder` in `claude plugin list --json` points to this trusted checkout. `CODEMAP_BIN` takes precedence.

- Verify without switching: `cargo run --locked -p xtask --bin activate-claude -- --check`.
- With activation approval, omit `--check` to build, probe and switch atomically. `--sync` skips unchanged verified selections.
- Watch: `cargo run --quiet --frozen -p xtask --bin activate-claude -- --watch`. Use a per-user LaunchAgent with `RunAtLoad`, `KeepAlive = { Crashed = true; }`, absolute checkout and Cargo paths, `CARGO_NET_OFFLINE=true` and `RUSTUP_AUTO_INSTALL=0`.

**The watcher executes checkout code as your user.** Before switching to untrusted code, run `launchctl bootout gui/$(id -u)/local.ast-codemap.activate-claude` and move the plist out of `~/Library/LaunchAgents`. To resume on a trusted checkout, restore it and run `launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/local.ast-codemap.activate-claude.plist`. Confirm `FSEvents: synchronized` and reconnect in `/mcp`.

## Required verification

[CI](workflows/ci.yml) checks the PR. The [release workflow](workflows/release.yml) independently checks the pinned commit. See [ADR-0003](../docs/adr/0003-ci-workflows-and-tests.md).

- Require [project checks](../AGENTS.md#checks), minimum Rust, workflow locks, dependency, license and fuzz checks, plus both macOS smoke tests. Compare all five notices in a fresh `target/publish-verify` archive before the dry run.
- Run `npm run check:hooks` and `mcp-publisher validate`. Where the host CLI is installed, run `hermes plugins validate hermes/ast-codemap`, `hermes plugins doctor hermes/ast-codemap --ci` and `agy plugin validate antigravity/ast-codemap --strict`. Report a missing host CLI; do not install one.
- Require [documentation checks](../.claude/rules/docs.md), a fresh build, audit, HTML validation and accessibility tests.
- Run Inspector and diagnostics against the same verified `CODEMAP_BIN`. [Recorded results](../docs/adr/0015-real-world-oracles.md) certify no new binary. Paid or live evaluations require separate approval.

## Publication and recovery boundaries

Workflow-only merges do not publish. Untagged dispatch is build-only. Create the annotated tag only after preflight, release-ref tests and both archive smoke tests pass. Reject conflicting tags.

Verify the GitHub Release archives against `SHA256SUMS`, crates.io, the rendered README’s `mcp-name:`, the Official MCP Registry, docs and installation checks independently.

Before recovery compare the failed revision, remote tag, active runs and all publication targets. Never assume a missing tag means an unpublished version. Do not bump, retag or duplicate a run to recover. External actions and local plugin refreshes require explicit authorization.
