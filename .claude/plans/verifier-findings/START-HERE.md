# Remaining constraint-verifier findings

## Outcome and mode

The `constraint-verifier` agent returns `Verdict: PASS` for this repository, with every validator in [`~/.gemini/config/AGENTS.md`](../../../../../.gemini/config/AGENTS.md) (`CANONICAL_UPSTREAM_COMMANDS`) exiting zero. The mode is implementation: a session that reads this folder executes [TASKS.md](TASKS.md) in order and does not stop at another plan.

The work starts from the checkpoint commit `42f83c0` on `master`. That commit fixed the handoff items; the verifier's report of 2026-12-09 lists what remains. The report is at `target/constraint-verifier-report-2026-12-09.md` (untracked build directory); [CONTEXT.md](CONTEXT.md) holds the findings this plan relies on, each confirmed against the code.

## Target roots

- Repository: `/Users/johnmclaughlin/projects/ast-codemap`, branch `master`.
- Rules: `~/.gemini/config/AGENTS.md` and `~/.gemini/config/agents/constraint-verifier.md`. Both changed on 2026-12-09; read them again before the first edit.

## Authority

| Date       | User's words                                                                   | Actions they name                                                                                                                                                                                                                                                                                                                                                         |
| ---------- | ------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 2026-12-09 | "commit the current state as a checkpoint and plan those findings as new work" | The checkpoint commit (done, `42f83c0`) and this plan.                                                                                                                                                                                                                                                                                                                    |
| 2026-12-09 | "Measure where possible, else remove (Recommended)"                            | Figures in the image generators with no measured source: extend the Rust example to measure what the index can; delete the rest, the ROI table included unless it is computable from the benchmark JSON.                                                                                                                                                                  |
| 2026-12-09 | "Remove the simulator (Recommended)"                                           | Delete the repository-scale slider and its scaled readouts from `components/BenchmarkDeck.astro`.                                                                                                                                                                                                                                                                         |
| 2026-12-09 | "Leave launchers out of this plan (Recommended)"                               | Keep the launcher bootstrap chain. Remove only the PowerShell casts and the empty `catch`.                                                                                                                                                                                                                                                                                |
| 2026-12-09 | "Probe real output, pin exact fields (Recommended)"                            | Antigravity and Hermes runners: capture one real output each, keep only field names that occur, fail on anything else, record the missing upstream schema. Check Antigravity's Python SDK first.                                                                                                                                                                          |
| 2026-12-09 | "Add read-only allow rules (Recommended)"                                      | T15: add literal read-only `command(...)` rules (git status/log/ls-files/diff/show/grep, cargo fmt --check/check/clippy/test, npx oxlint/oxfmt --check/tsrs, npm run check/validate/doctor/audit/build, claude and agy plugin validate, plus cd/echo/ls/wc/grep) to `permissions.allow` in `~/.gemini/antigravity-cli/settings.json`, then rerun the constraint-verifier. |
| 2026-12-09 | "Claude, Codex, Hermes now (Recommended)"                                      | T12: re-run Claude, Codex and Hermes on all three tasks with `--merge` (about $1–3 Claude API spend), keep the stored Antigravity rows, and refresh Antigravity when its Gemini quota returns on 2026-12-13.                                                                                                                                                              |
| 2026-12-09 | "use taskcreate to load every task then execute to completion"                 | Approval of this plan: every task in TASKS.md, loaded as native tasks, and the paid runs T11 names, up to its stated amount.                                                                                                                                                                                                                                              |
| 2026-12-08 | "One local commit (Recommended)"                                               | Local commits on `master`, no push. This plan commits each finished task locally.                                                                                                                                                                                                                                                                                         |

No row authorizes a push, a release, or a paid benchmark run. [`approvals.md`](../../../../../.claude/rules/approvals.md) says: "Ask first only for an action that no request or approved plan names, and only when it is on this list: spending money or adding a recurring cost". T11 names its paid runs and their measured cost, so approving this plan approves those runs up to the stated amount. T12 holds the only step this plan leaves to the user: its cost is unknown until T11 finishes, so that rule applies to it.

## Approval trace

| Approved item                                                                                                      | Source                                                                             | Task                                                                         |
| ------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| `tsrs` exits non-zero on `node_modules` declarations                                                               | Verifier report, "Surface Scanned"; AGENTS.md missing capability 6                 | T1                                                                           |
| Hooks registered without a `matcher`; `sh -c` wrapper in Codex hooks                                               | Verifier report, "Hooks and launchers"; AGENTS.md constraint 7                     | T2                                                                           |
| Ajv `strict: false`                                                                                                | Verifier report, `bench-headless-agents.mts` section                               | T3                                                                           |
| Hand-written and duplicated schemas for repo-owned outputs                                                         | Verifier report, prior findings 1, 3 and 5                                         | T4, T5                                                                       |
| Four copies of the Cargo metadata schema                                                                           | Verifier report, `release.mts` section                                             | T4                                                                           |
| Hand-typed figures and fabricated metadata in the benchmark script                                                 | Verifier report, `bench-headless-agents.mts` section                               | T6                                                                           |
| Antigravity and Hermes output read by guessing                                                                     | Verifier report; user decision "Probe real output, pin exact fields (Recommended)" | T7                                                                           |
| Rust example: fixed expectations, shadow structs, silent defaults, unmeasured repo label                           | Verifier report, `agent_vs_codemap.rs` section                                     | T5                                                                           |
| Figures with no measured source                                                                                    | User decision "Measure where possible, else remove (Recommended)"                  | T5, T8, T9                                                                   |
| Hand-typed figures in the OG generator                                                                             | Verifier report, `generate-og-images.mts` section                                  | T8                                                                           |
| Hand-typed figures in the marketing generator                                                                      | Verifier report, `generate-marketing-assets.mts` section                           | T9                                                                           |
| Untyped inline scripts and hand-typed lists in the three components                                                | Verifier report, "Astro components"                                                | T10                                                                          |
| Repository-scale simulator                                                                                         | User decision "Remove the simulator (Recommended)"                                 | T10                                                                          |
| Launcher bootstrap chain and PowerShell 5 support                                                                  | Verifier report, "Hooks and launchers"                                             | Excluded: owner 2026-12-09: "Leave launchers out of this plan (Recommended)" |
| PowerShell casts and empty `catch`                                                                                 | User decision, same answer                                                         | T13                                                                          |
| Claude codemap-mode token anomaly                                                                                  | Session finding of 2026-12-09                                                      | T11                                                                          |
| Stale stored benchmark payloads                                                                                    | Session finding of 2026-12-09                                                      | T12                                                                          |
| Release script hand parsing, hand lists and swallowed errors                                                       | Verifier report, `release.mts` section                                             | T13                                                                          |
| CI `.mjs` check narrower than the release check; unpinned Codex schema source; hand-kept schema list in `build.rs` | Verifier report, "Config"                                                          | T13                                                                          |
| Missing-capability entries without quoted upstream evidence                                                        | Verifier report, "Missing-capability claims"                                       | T14                                                                          |
| Verifier `Verdict: PASS`                                                                                           | AGENTS.md Gate 3, item 4                                                           | T15                                                                          |

## Governing instructions

- `~/.gemini/config/AGENTS.md`: the constraints, the canonical commands and the output format for the final report.
- `~/.claude/rules/verification.md`: when checks run and how commits are made.
- `~/.claude/rules/approvals.md`: what needs the user's approval.

## Constraints specific to this plan

- Every figure a page, image or report shows comes from `docs/_generated/visual-widgets.json`, `docs/_generated/headless-agent-benchmarks.json` or a measurement made in the same run. A figure with no such source is deleted, not retyped.
- One declaration owns each repo-owned data shape. Its JSON Schema and TypeScript types are generated from that declaration; no second hand-written copy exists in any language.
- `docs/_generated/headless-agent-benchmarks.json` holds published numbers. Only T12 changes its measured values.
- Stop and ask the user when a task would need a cast, `any`, a regex, a hand-written fallback or a hand-copied figure to finish, or when the verifier returns `Verdict: FAIL` after T15.

## First action

Read this file, [TASKS.md](TASKS.md) and [CONTEXT.md](CONTEXT.md). Run `git status --short` and `git log --oneline -3` to confirm the tree is clean at or after `42f83c0`. Start T1.

The session that wrote this plan stops after committing it, so the executing session is the only writer.

## Completion

All tasks in [TASKS.md](TASKS.md) are `completed`, T15's verifier report ends with `Verdict: PASS` and shows the commands it ran, and the final reply uses the four `OUTPUT_FORMAT` sections of AGENTS.md.
