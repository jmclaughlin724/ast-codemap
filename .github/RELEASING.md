# Releasing `ast-codemap`

Release from a clean revision with passing checks on that revision.

## Changelog and version consistency

Use `docs/changelog/vX-Y-Z.mdx` with a 70–155 character `description` and `changelog.version: X.Y.Z`. If tagged, draft the next version. The active version requires a non-draft entry.

Keep `Cargo.toml`, both Cargo locks, `plugin.json`, four packaged plugins, `server.json` and the README and marketing pins consistent. Leave both marketplaces and `Formula/ast-codemap.rb` on the previous release: the [install pins workflow](workflows/install-pins.yml) moves them after publication.

## Local Claude Code development

Build with `cargo build --release --locked`, then start Claude Code with [`--plugin-dir`](https://code.claude.com/docs/en/plugins/create#develop-without-a-marketplace) and `CODEMAP_BIN` set to the build:

```bash
CODEMAP_BIN="$PWD/target/release/codemap" claude --plugin-dir "$PWD/claude/ast-codemap"
```

Run `/reload-plugins` after editing plugin files. Start a new session after rebuilding the binary.

## Required verification

[CI](workflows/ci.yml) checks the PR and every push to `master`. The [release workflow](workflows/release.yml) independently checks the tagged commit. See [ADR-0003](../docs/adr/0003-ci-workflows-and-tests.md).

- Require [project checks](../AGENTS.md#checks), minimum Rust, workflow locks, dependency, license and fuzz checks, plus both macOS smoke tests. CI requires all five license notices in the package file list.
- Run `npm run check:hooks` and `mcp-publisher validate`. Where the host CLI is installed, run `hermes plugins validate hermes/ast-codemap`, `hermes plugins doctor hermes/ast-codemap --ci` and `agy plugin validate antigravity/ast-codemap --strict`. Report a missing host CLI; do not install one.
- Require [documentation checks](../.claude/rules/docs.md), a fresh build, audit, HTML validation and accessibility tests.
- Run Inspector and diagnostics against the same verified `CODEMAP_BIN`. [Recorded results](../docs/adr/0015-real-world-oracles.md) certify no new binary. Run paid or live evaluations only when requested.

## Publication and recovery boundaries

Merging never publishes. Pushing a version tag does, so push one only for a requested release.

1. Merge the version bump. Installs stay on the previous release.
2. Run `gh workflow run release.yml` for a dry run. It tests `master` and both macOS archives and publishes nothing.
3. When CI on that `master` commit has passed, run `git tag vX.Y.Z && git push origin vX.Y.Z` from it. The `Release tags` ruleset rejects a `v*` tag on a commit without passing required checks, and prevents moving or deleting one.
4. The [release workflow](workflows/release.yml) rejects a tag that is not on `master` or does not match the version. It tests the commit, builds and attests both archives, publishes to GitHub, crates.io and the MCP Registry, then deploys the docs. The `release` environment accepts only `v*` tags.
5. The [install pins workflow](workflows/install-pins.yml) points both marketplaces and the Homebrew formula at the release, tests the formula and opens a pull request that merges itself after CI. [GitHub holds CI on a pull request opened by a workflow](https://docs.github.com/en/actions/concepts/security/github_token#when-github_token-triggers-workflow-runs), so select **Approve workflows to run** on it.

To deploy a docs fix between releases, run the [docs workflow](workflows/docs.yml) manually.

Verify the GitHub Release archives against `SHA256SUMS` and `gh attestation verify <archive> --repo jmclaughlin724/ast-codemap`, crates.io, the rendered README’s `mcp-name:`, the Official MCP Registry, marketplace pins, Homebrew formula, docs and installation checks independently.

To recover, use GitHub’s “Re-run failed jobs”. Published releases are immutable, so if the fix needs a new commit, release a new version.
