# Releasing `ast-codemap`

Release requires explicit authorization, a clean revision and passing checks on that revision.

## Changelog and version consistency

Use `docs/changelog/vX-Y-Z.mdx` with a 70–155 character `description` and `changelog.version: X.Y.Z`. If tagged, draft the next version. The active version requires a non-draft entry.

Keep `Cargo.toml`, both Cargo locks, `plugin.json`, four packaged plugins, `server.json` and marketing pins consistent. Neither marketplace may pin a `ref` or `sha`.

## Local Claude Code development

Build with `cargo build --release --locked`, then start Claude Code with [`--plugin-dir`](https://code.claude.com/docs/en/plugins/create#develop-without-a-marketplace) and `CODEMAP_BIN` set to the build:

```bash
CODEMAP_BIN="$PWD/target/release/codemap" claude --plugin-dir "$PWD/claude/ast-codemap"
```

Run `/reload-plugins` after editing plugin files. Start a new session after rebuilding the binary.

## Required verification

[CI](workflows/ci.yml) checks the PR. The [release workflow](workflows/release.yml) independently checks the pinned commit. See [ADR-0003](../docs/adr/0003-ci-workflows-and-tests.md).

- Require [project checks](../AGENTS.md#checks), minimum Rust, workflow locks, dependency, license and fuzz checks, plus both macOS smoke tests. CI requires all five license notices in the package file list.
- Run `npm run check:hooks` and `mcp-publisher validate`. Where the host CLI is installed, run `hermes plugins validate hermes/ast-codemap`, `hermes plugins doctor hermes/ast-codemap --ci` and `agy plugin validate antigravity/ast-codemap --strict`. Report a missing host CLI; do not install one.
- Require [documentation checks](../.claude/rules/docs.md), a fresh build, audit, HTML validation and accessibility tests.
- Run Inspector and diagnostics against the same verified `CODEMAP_BIN`. [Recorded results](../docs/adr/0015-real-world-oracles.md) certify no new binary. Paid or live evaluations require separate approval.

## Publication and recovery boundaries

Merging never publishes. Pushing a version tag does, so push one only with explicit approval, from a verified `master` commit: `git tag vX.Y.Z && git push origin vX.Y.Z`. The [release workflow](workflows/release.yml) tests the tag, builds both macOS archives, then publishes to GitHub, crates.io and the MCP Registry, and deploys the docs. To deploy a docs fix between releases, run the [docs workflow](workflows/docs.yml) manually.

Verify the GitHub Release archives against `SHA256SUMS`, crates.io, the rendered README’s `mcp-name:`, the Official MCP Registry, docs and installation checks independently.

To recover, use GitHub’s “Re-run failed jobs”. Never move or reuse a published tag; if the fix needs a new commit, release a new version. External actions and local plugin refreshes require explicit authorization.
