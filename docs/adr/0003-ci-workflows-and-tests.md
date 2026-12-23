# ADR-0003: CI workflows and the end-to-end test harness

## Status

Accepted, 2026-12-11. [ADR-0017](0017-test-placement-and-repository-checks.md) supersedes the test layout.

## Context

[CI](../../.github/workflows/ci.yml) checks PRs and manual dispatches. [Release](../../.github/RELEASING.md) and [Pages](../../.github/workflows/docs.yml) have separate triggers. See the [workflow rules](../../.claude/rules/release.md).

## Decisions

- Every job runs on every pull request. The required `Workflows (actionlint & zizmor)` job needs all of them and passes only if each succeeded, because [GitHub counts a skipped required check as success](https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/collaborating-on-repositories-with-code-quality-features/troubleshooting-required-status-checks). It follows [Cargo’s `conclusion` job](https://github.com/rust-lang/cargo/blob/master/.github/workflows/main.yml). TypeScript is also required independently.
- [Action locks](../../.github/workflows/actions.lock) bind direct and transitive commits to repository identities. Use least privilege, explicit concurrency, credential-free checkouts and `env:` for workflow inputs. [Dependabot PRs](../../.github/workflows/dependabot-auto-merge.yml) use [GitHub’s auto-merge](https://docs.github.com/en/code-security/dependabot/working-with-dependabot/automating-dependabot-with-github-actions#enabling-automerge-on-a-pull-request), so the `master` ruleset decides when they merge.
- A matrix splits the CLI tests into four partitions from one archive, as [nextest documents](https://nexte.st/docs/ci-features/partitioning/). The declared `rust-version` is checked with [`cargo hack`](https://doc.rust-lang.org/cargo/guide/continuous-integration.html#verifying-rust-version). Release builds target Apple Silicon and Intel. Oxcgen and the marketplace installation check run on Apple Silicon.
- `tsrs_core` 7.1.0 requires `unicode-id-start` 1.1.2. Its [tables](https://github.com/Boshen/unicode-id-start/blob/4d4a4453dd04501056f1f6bbf959dd64189a2987/README.md#license) require both Unicode and MIT notices. The [license exception](../../deny.toml) applies only to that version.
- Pyright checks the Hermes plugin against Hermes v1.1.0, which [CI](../../.github/workflows/ci.yml) checks out by commit into `target/python/hermes-imports/`. For local Pyright, check out the same commit there and run `python3 -m venv --without-pip target/python/venv`. Never install or execute it.
- [Release](../../.github/workflows/release.yml) installs Go for `go work edit -json`, disables cache restoration and serializes runs. It runs on version tags, as the [crates.io](https://crates.io/docs/trusted-publishing) and [MCP Registry](https://modelcontextprotocol.io/registry/github-actions) guides describe, and follows GitHub’s [draft, attach, publish order](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases#best-practices-for-publishing-immutable-releases). The MCP Registry publisher is verified with Sigstore. Registries use GitHub OIDC without fallback tokens. Pages accepts deployments only from `master`, so the release [dispatches](https://docs.github.com/en/actions/concepts/security/github_token) the docs workflow last. Merging never deploys the docs.
- Each CLI test owns its repository and `HOME`. Copy executables in a child process and set timestamps through a read-only handle to prevent inherited writable descriptors causing `ETXTBSY`.
