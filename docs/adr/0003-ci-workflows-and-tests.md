# ADR-0003: CI workflows and the end-to-end test harness

## Status

Accepted, 2026-12-11. [ADR-0017](0017-test-placement-and-repository-checks.md) supersedes the test layout.

## Context

[CI](../../.github/workflows/ci.yml) checks PRs and manual dispatches. [Release](../../.github/RELEASING.md) and [Pages](../../.github/workflows/docs.yml) have separate triggers. See the [workflow rules](../../.claude/rules/release.md).

## Decisions

- Compare the test merge with its first parent so updates cannot hide earlier changes. Manual dispatch selects all checks. The required `Workflows (actionlint & zizmor)` job aggregates all outcomes, including `workflow_lint`. Only classifier-excluded jobs may skip. TypeScript remains independently required.
- [Action locks](../../.github/workflows/actions.lock) bind direct and transitive commits to repository identities. Use least privilege, explicit concurrency, credential-free checkouts and `env:` for workflow inputs. [Dependabot PRs](../../.github/workflows/dependabot-auto-merge.yml) use [GitHub’s auto-merge](https://docs.github.com/en/code-security/dependabot/working-with-dependabot/automating-dependabot-with-github-actions#enabling-automerge-on-a-pull-request), so the `master` ruleset decides when they merge.
- Four CLI partitions and diagnostics share one nextest archive. Require an upload digest and reject download mismatches. Release builds target Apple Silicon and Intel. Oxcgen and the marketplace installation check run on Apple Silicon.
- `tsrs_core` 7.1.0 requires `unicode-id-start` 1.1.2. Its [tables](https://github.com/Boshen/unicode-id-start/blob/4d4a4453dd04501056f1f6bbf959dd64189a2987/README.md#license) require both Unicode and MIT notices. The [license exception](../../deny.toml) applies only to that version.
- The [Hermes pin](../../schemas/hermes-source.json) binds reviewed schemas and imports to one revision. For local Pyright use `python3 -I -m venv --without-pip target/python/venv` and supply only `agent/` and `hermes_cli/` from that revision under `target/python/hermes-imports/`. Never install or execute downloaded code. The [native check](../../xtask/src/bin/hermes-imports.rs) verifies fresh and cached inputs.
- [Release](../../.github/workflows/release.yml) installs Go for `go work edit -json`, disables cache restoration and serializes runs. It runs on version tags, as the [crates.io](https://crates.io/docs/trusted-publishing) and [MCP Registry](https://modelcontextprotocol.io/registry/github-actions) guides describe, and follows GitHub’s [draft, attach, publish order](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases#best-practices-for-publishing-immutable-releases). The MCP Registry publisher is verified with Sigstore. Registries use GitHub OIDC without fallback tokens. Pages defers only on a missing release (404).
- Each CLI test owns its repository and `HOME`. Copy executables in a child process and set timestamps through a read-only handle to prevent inherited writable descriptors causing `ETXTBSY`.
