# Releasing `ast-codemap`

Release from a clean revision with passing checks on that revision.

## Changelog and version consistency

Compare the published Rust API, CLI behavior and MCP schemas separately against the previous release before choosing a version. Follow [Cargo compatibility](https://doc.rust-lang.org/cargo/reference/semver.html): moving public Rust items or breaking exhaustive struct literals in `0.5.x` requires a new `0.6.x` line, not another patch. Document consumer migrations and verify them against both versions.

Use `docs/changelog/vX-Y-Z.mdx` with a 70–155 character `description` and `changelog.version: X.Y.Z`. If tagged, draft the next version. The active version requires a non-draft entry.

Keep `Cargo.toml`, both Cargo locks, `plugin.json`, four packaged plugins, `server.json` and the README and marketing pins consistent. Leave both marketplaces and `Formula/ast-codemap.rb` on the previous release: the [install pins workflow](workflows/install-pins.yml) moves them after publication.

## Local Claude Code development

Build with `cargo build --release --locked`, then start Claude Code with [`--plugin-dir`](https://code.claude.com/docs/en/plugins/create#develop-without-a-marketplace) and `CODEMAP_BIN` set to the build:

```bash
CODEMAP_BIN="$PWD/target/release/codemap" claude --plugin-dir "$PWD/claude/ast-codemap"
```

Run `claude plugin validate --strict ./claude/ast-codemap`, then check `claude --plugin-dir "$PWD/claude/ast-codemap" plugin list --json` for the enabled `ast-codemap@inline` entry pointing at the working tree. An installed marketplace copy can appear alongside it. In the new session, check `/mcp`, invoke `/ast-codemap:ast-codemap`, and run `impact` on a directory containing an imported file, then on the same directory plus a missing path. Require the known dependent in both results and `selection_complete` to change from `true` to `false` with the missing path in `changed_not_indexed`. A version match or a connected server alone is insufficient.

For a separate local Inspector probe of the launcher, pass `-e "CODEMAP_BIN=$PWD/target/release/codemap"` to `mcp-inspector --cli` explicitly. Inspector does not forward arbitrary shell variables to stdio servers. This is a development check, never proof of an installed upgrade. Run `/reload-plugins` after editing plugin files. Start a new session after rebuilding the binary.

## Required verification

[CI](workflows/ci.yml) checks the PR and every push to `master`. The [release workflow](workflows/release.yml) independently checks the tagged commit. See [ADR-0003](../docs/adr/0003-ci-workflows-and-tests.md).

- Require [project checks](../AGENTS.md#checks), minimum Rust, workflow locks, dependency, license and fuzz checks, plus both macOS smoke tests. A reviewed staging unit is not a clean revision: on the approved commit, check all five notices with `cargo package --list --locked` and run `cargo publish --dry-run --locked`. A file list alone does not verify the package build.
- Run `npm run check:hooks`. When installed and executable, run `hermes plugins validate hermes/ast-codemap`, `hermes plugins doctor hermes/ast-codemap --ci` and `agy plugin validate antigravity/ast-codemap --strict`. Report missing CLIs and broken launchers separately; do not install one. Import checks do not prove native activation.
- `mcp-publisher validate` [sends `server.json` to the registry](https://github.com/modelcontextprotocol/registry/blob/main/docs/reference/api/official-registry-api.md) without publishing it. Obtain authorization to send the manifest before running this release check. Local schema tests do not replace it.
- Require [documentation checks](../.claude/rules/docs.md), a fresh build, audit, HTML validation and accessibility tests.
- Run Inspector and diagnostics against the same verified `CODEMAP_BIN`. [Recorded results](../docs/adr/0015-real-world-oracles.md) certify no new binary. Run paid or live evaluations only when requested.

## Publication and recovery boundaries

Merging never publishes. Pushing a version tag does, so push one only for a requested release.

1. Merge the version bump. Installs stay on the previous release.
2. Run `gh workflow run release.yml` for a dry run. It tests `master` and both macOS archives and publishes nothing.
3. Confirm the live `Release tags` ruleset requires the intended checks on that exact `master` commit and protects tags from deletion and movement. Verify the `release` environment allows only `v*` tags and the registry publishers trust it. Once checks pass and publication is authorized, run `git tag vX.Y.Z && git push origin vX.Y.Z` from that commit.
4. The [release workflow](workflows/release.yml) rejects a tag outside `master` history or with the wrong version. It tests each unpacked macOS executable with the locked Inspector, attests both archives, then publishes to GitHub, crates.io and the MCP Registry.
5. After registry publication, the release passes `release_tag`, `release_sha`, `release_run_id` and `release_attempt` to [Pages](workflows/docs.yml) and [install pins](workflows/install-pins.yml) on `master`. It waits for both downstream run IDs linked in the job summaries. Pages builds the tagged commit. The pins job verifies registry records, archives and both formula digests, tests an updated formula and requests auto-merge of a PR, or reports that the pins already match.
6. A successful pins job does **not** mean the PR merged. Open its summary link, [approve the workflow runs if GitHub holds them](https://docs.github.com/en/actions/concepts/security/github_token#when-github_token-triggers-workflow-runs), check both [installer jobs](workflows/installers.yml) and confirm the merged pins.

Supply all four inputs or leave all four blank. With a release identity, both workflows verify the latest tag, its remote commit, the source run and attempt, and the latest result of each publisher. They repeat the check before Pages deployment, the pins branch push, PR creation and the auto-merge request. A rerun can invalidate the attempt without changing the tag. If a check fails, inspect any earlier writes before [retrying](#recover-an-interrupted-publication).

For a docs fix between releases, dispatch Pages from `master` with all four inputs blank. It deploys the selected commit only for the current published version. With blank inputs the pins job reconciles the latest release, as on its daily schedule. An advance requires one unambiguous publication run and keeps that run’s selected attempt through the update. Multiple matches require the explicit run and attempt. Missing records, incomplete job pages or unsuccessful publisher outcomes block advancement.

Verify both archives against `SHA256SUMS` and `gh attestation verify <archive> --repo jmclaughlin724/ast-codemap --signer-workflow jmclaughlin724/ast-codemap/.github/workflows/release.yml --source-ref refs/tags/<tag> --source-digest <sha>`. Already-pinned releases from before attestations are checked against their bytes and formula pins, not retroactively certified. Verify crates.io, the rendered README’s `mcp-name:`, the Official MCP Registry, marketplace pins, Homebrew formula, docs and installation checks independently.

On `master` the installer workflow tests fresh installs and a Claude version upgrade with a local catalog. For a hosted upgrade, verify a previous installation separately in an authorized disposable profile. Refresh the Git marketplace, update the plugin, restart the client, and compare its actual plugin path, executable digest and MCP behavior with the release. Codex `plugin marketplace upgrade` refreshes the catalog; a refreshed catalog is not proof that existing plugin code changed. Report upgrades as unverified until the normal host loads the new implementation without `CODEMAP_BIN`.

### Recover an interrupted publication

Compare the original run’s commit, tag, archive digests and published versions at each destination. Check for an active attempt and inspect downstream run IDs and the pins PR before retrying. A timeout or cancellation is not evidence that nothing was written.

- If the first missing operation is safe to repeat and GitHub offers the [job rerun](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs), rerun only that job and its dependents. Do not rebuild or republish existing artifacts.
- If only a downstream job failed, retry that run or dispatch only the missing consumer on `master` with the original tag, full commit SHA, release run ID and its current attempt number. Do not use the downstream run ID as the source. A superseded release or attempt must not replace a newer deployment or pin.
- For an unknown result, conflicting digest or unavailable safe retry, stop and resolve the discrepancy. Never move a published tag. Changes requiring another commit need a new version.
