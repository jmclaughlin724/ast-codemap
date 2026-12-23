# Releasing `ast-codemap`

Release requires explicit authorization, a clean revision and passing checks on that revision.

## Changelog and version consistency

Use `docs/changelog/vX-Y-Z.mdx` with a 70–155 character `description` and `changelog.version: X.Y.Z`. If tagged, draft the next version. The active version requires a non-draft entry.

Keep `Cargo.toml`, both Cargo locks, `plugin.json`, four packaged plugins, `server.json` and marketing pins consistent. Neither marketplace may pin a `ref` or `sha`.

## Local Claude Code development

Confirm `readFromFolder` in `claude plugin list --json` points to this trusted checkout. `CODEMAP_BIN` takes precedence.

- Verify without switching: `cargo run --locked -p xtask --bin activate-claude -- --check`.
- With activation approval, omit `--check` to build, probe and switch atomically. `--sync` skips unchanged verified selections.
- Watch while developing: run `cargo run --quiet --frozen -p xtask --bin activate-claude -- --watch` in a terminal. Do not install it as a LaunchAgent: `launchd.plist(5)` advises against `RunAtLoad`, and a login job would activate builds nobody approved.

**The watcher executes checkout code as your user.** Stop it before switching to untrusted code. Start a new session or reconnect in `/mcp` to use an activated build.

## Required verification

[CI](workflows/ci.yml) checks the PR. The [release workflow](workflows/release.yml) independently checks the pinned commit. See [ADR-0003](../docs/adr/0003-ci-workflows-and-tests.md).

- Require [project checks](../AGENTS.md#checks), minimum Rust, workflow locks, dependency, license and fuzz checks, plus both macOS smoke tests. Compare all five notices in a fresh `target/publish-verify` archive before the dry run.
- Run `npm run check:hooks` and `mcp-publisher validate`. Where the host CLI is installed, run `hermes plugins validate hermes/ast-codemap`, `hermes plugins doctor hermes/ast-codemap --ci` and `agy plugin validate antigravity/ast-codemap --strict`. Report a missing host CLI; do not install one.
- Require [documentation checks](../.claude/rules/docs.md), a fresh build, audit, HTML validation and accessibility tests.
- Run Inspector and diagnostics against the same verified `CODEMAP_BIN`. [Recorded results](../docs/adr/0015-real-world-oracles.md) certify no new binary. Paid or live evaluations require separate approval.

## Publication and recovery boundaries

Merging never publishes. Run the [release workflow](workflows/release.yml) from `master`: by default it only builds and tests. With `publish` selected, `gh release create` uploads the archives to a draft, then publishes it and creates the tag, after the tests and both archive smoke tests pass. An existing tag stops the run.

Verify the GitHub Release archives against `SHA256SUMS`, crates.io, the rendered README’s `mcp-name:`, the Official MCP Registry, docs and installation checks independently.

To recover, compare the failed revision, remote tag, active runs and all publication targets, then use GitHub’s “Re-run failed jobs”, which keeps the same commit. If the fix needs a new commit and nothing was published, start a new run. Never move or reuse a published tag. External actions and local plugin refreshes require explicit authorization.
