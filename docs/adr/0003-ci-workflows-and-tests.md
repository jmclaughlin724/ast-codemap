# ADR-0003: CI workflows and the end-to-end test harness

## Status

Accepted, 2026-12-11.

## Code

`.github/workflows/ci.yml`, `.github/workflows/docs.yml`, `.github/workflows/release.yml`, `tests/cli.rs`

## Context

CI runs the repository's own gates on each push, deploys the docs site and publishes releases. [`.claude/rules/release.md`](../../.claude/rules/release.md) owns the SHA pins of actions, the exit status of a step and how a workflow input reaches a shell step. [`.github/RELEASING.md`](../../.github/RELEASING.md) owns what each gate runs.

## Decisions

- The crates.io publish in `release.yml` authenticates only with Trusted Publishing (OIDC). When that step fails, the job fails; it never falls back to a long-lived token.
- `ci.yml` checks out the whole history (`fetch-depth: 0`), because the marketplace-pin check reads the release tags. `docs.yml` does the same, because `lastModified: "git"` reads the last commit of each page.
- The repository gate step of `ci.yml` uses the `claude` binary of the Agent SDK's platform package, which `npm ci` installs at the version that the lockfile pins.
- The Windows launcher step runs `./scripts/codemap.ps1 --version`, verifies MCP `tools/list --strict` and `file_context` over stdio through `./scripts/codemap.ps1 mcp`, and runs the Codex launcher in a child `pwsh`, as the Codex manifest's `commandWindows` runs it, so `2>&1` captures its stderr. The step ends with `exit 0`, because GitHub appends `exit $LASTEXITCODE` to a `pwsh` step (workflow syntax, "Exit codes and error action preference"), which would report the probe's intended exit 1; each check before it throws on failure.
- Every workflow declares least-privilege `permissions:` with explanatory comments, explicit `concurrency:`, and `persist-credentials: false` on `actions/checkout`, and passes every workflow expression into `run:` via `env:`. `ci.yml` audits all workflows with pinned `actionlint` and `zizmor --persona pedantic`, checks Rust dependency hygiene with `cargo machete`, `cargo deny`, and `fuzz/Cargo.toml` clippy, checks npm deps and TS/Astro module reachability with `oxcgen inspect` (`check:deps`), gates built docs with `html-validate` and Playwright + `@axe-core/playwright` (`check:docs-a11y`), and gates Rust toolchain installation, AST tests, docs/a11y checks, `check:diagnostics`, and `check:mcp-inspector` in `Docs and release gate` on `needs.changes` path outputs so non-code and marketplace-pin commits finish in under a minute. `fuzz.yml` pins a dated `nightly-YYYY-MM-DD` toolchain, `release.yml` disables cache restoration (supply-chain cache-poisoning defense), runs full `cargo fmt`, `cargo clippy`, `cargo test`, and `npm run check:repository` on the release ref in `Test the release ref`, and smoke-tests each unpacked platform archive directly (`--version`, `init --local`, `index`, `--json map`, `--json context`, `--json diagnostics`, and `mcp` `initialize` + `tools/list`) without recompiling `tests/cli.rs` in `test` profile across all 6 runners. `schema-drift.yml` tracks SchemaStore HEAD alongside the Agent SDK and Codex releases.
- On Unix the `Test` step runs `plugin_folder_launchers_run_a_release_binary_or_name_the_release`, which runs the POSIX launcher of every plugin folder with no `codemap` on `PATH`.
- `docs.yml` follows GitHub's Astro Pages starter workflow (`actions/starter-workflows`, `pages/astro.yml`). Its `push` trigger filters on docs-relevant paths so non-docs and marketplace-pin commits do not redeploy unchanged pages; `release.yml`'s `sync-docs` dispatches it once after a release publishes. It defers a version-bump push only when the GitHub Release is missing (HTTP 404); any other answer fails the job. It uploads hidden files, because `dist/.well-known` holds the agent discovery files.
- The trailing `# vN` comment after each pinned SHA names the release that the SHA came from, because the SHA alone does not show it.
- Each end-to-end test in `tests/cli.rs` owns its git repository and its `HOME`. The index then lands in a temporary cache directory, and no user or system git configuration applies.
- On Unix, a test that runs a binary or script it copied makes the copy with a `cp` child process (`copy_in_child_process`) and sets its modification time through a read-only handle, which `File::set_times` allows. The test process must never hold an executable open for writing: another test thread that forks at that moment hands the writable descriptor to its child until the child's `exec`, and running the file then fails with `ETXTBSY` ("Text file busy", rust-lang/rust#114554, open; the Linux fix was reverted). Release run `48751872094` failed this way on aarch64 Linux in `another_codemap_binary_extracts_every_file_again`. Windows has no `ETXTBSY`, and its `SetFileTime` needs write access, so the Windows copy stays in-process.
