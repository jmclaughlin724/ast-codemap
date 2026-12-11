# Fixes from the 2026-12-10 audit handoffs

## Outcome and mode

Every finding from the 2026-12-10 handoff batches that still holds against the code and its upstream owners is fixed, measured on an idle machine, pushed with CI followed, and released as v0.4.0 once every gate passes. The remaining work of the [`verifier-findings`](../verifier-findings/START-HERE.md) plan (its T12 and T15) also finishes.

The mode is implementation. A session that reads this folder executes [TASKS.md](TASKS.md) in the order under "Execution order" and does not stop at another plan.

Earlier sessions are not a source. The user said on 2026-12-10: "you cannot reasonably Take anything that happened in previous sessions seriously, and you must reaudit against upstream standards and best practices to confirm the optimal course of action." The planning session re-derived each fact in [CONTEXT.md](CONTEXT.md) on 2026-12-10, and marks the facts it read itself apart from the ones a read-only checker quoted. Each task still starts by reading the upstream owner its row names, and treats every recorded fact as a claim to confirm before acting (planner skill, "Execute and resume", step 1).

## Target roots

- Repository: `/Users/johnmclaughlin/projects/ast-codemap`, branch `master`, planned at `1a9f62a`.
- Related plan in this repository: `.claude/plans/verifier-findings/`. P1 reconciles its statuses; M4 finishes its T12 and T15.
- The user-level hook suite has its own plan, `~/.claude/plans/hook-corrections/`. This plan changes nothing under `~/.claude`.

## Authority

| Date       | User's words                                                                                                                                                                                                                                      | Actions they name                                                                                                                                                                                                     |
| ---------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 2026-12-10 | "the following handoffs need to be consolidated, audited against upstream best practices and standards, and properly validated against the state of the repo."                                                                                    | This plan and the plan in `~/.claude/plans/hook-corrections/`.                                                                                                                                                        |
| 2026-12-10 | "you cannot reasonably Take anything that happened in previous sessions seriously, and you must reaudit against upstream standards and best practices to confirm the optimal course of action."                                                   | Every fact and fix is re-derived from the code, installed sources and live upstream documentation; no earlier status, handoff fix or session-recorded decision is relied on.                                          |
| 2026-12-10 | "Cut v0.4.0 last (Recommended)" (answer on a question card)                                                                                                                                                                                       | M3 runs `npm run release:cut` for v0.4.0, which publishes the GitHub Release and the crates.io crate, after every gate passes.                                                                                        |
| 2026-12-10 | Approval of the consolidated plan in plan mode                                                                                                                                                                                                    | Every task in [TASKS.md](TASKS.md): the local commits, the push and CI fixes in M2, the release in M3, and the benchmark and verifier runs in M4 with each run's reported cost recorded.                              |
| 2026-12-10 | "this clearly is not going to be an option to use sqlparser. you need to audit the root purpose for this even being necessary. what's the point of this and how is it used?", then "Remove SQL parsing (Recommended)" (answer on a question card) | S1 removes the SQL extractor, the SQL resolver, `sqlparser`, the `sql_items` table and the `[sql]` setting with no compatibility path; `.sql` files become tracked non-code files. M3 no longer waits on `sqlparser`. |

No other row authorizes anything. The `verifier-findings` authority table is not relied on, because its action columns were written by earlier sessions.

## Approval trace

The source batches are named in [CONTEXT.md](CONTEXT.md), "Source batches". Each finding's verdict and evidence are in CONTEXT.md under the task that owns it.

| Approved item                                                                                                               | Source                                                                                      | Task   |
| --------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- | ------ |
| Stale statuses, `Check:` lines and contradictions in the `verifier-findings` plan                                           | Batch A handoff 3, batch B handoff 5, batch D handoff 2, batch E handoff 6 and its addendum | P1     |
| Hermes's install scanner blocks the plugin                                                                                  | Batch A handoff 1, batch B handoff 2, batch D handoff 1, batch E handoff 2                  | K1     |
| A fresh plugin install cannot start `codemap`; launcher defects                                                             | Batch B handoff 1, batch E handoff 1 and its addendum                                       | K2     |
| `assert!` in the SQL statement loop                                                                                         | Batch D handoff 4, batch E handoff 3                                                        | R1     |
| SQL client-command defects (`DELIMITER $$`, psql `\g`, tokenizer rejection, dropped parse errors, hand-copied client rules) | Batch E handoff 3 addendum                                                                  | R1     |
| FTS5 table `symbols_fts` is not indexed                                                                                     | Batch A handoff 5, batch D handoff 3                                                        | R1, M3 |
| No test for the `flow` reason                                                                                               | Batch D handoff 5                                                                           | R2     |
| JavaScript and TypeScript extraction and config matching                                                                    | Batch E handoff 8                                                                           | R2     |
| Index consistency with several writers; hidden files                                                                        | Batch E handoff 9                                                                           | R3     |
| Rust, Python and Go extraction and resolution                                                                               | Batch E handoff 10                                                                          | R4     |
| Codex and Antigravity hooks miss MCP tool writes                                                                            | Batch B handoff 3, batch E handoff 11 item 8                                                | R5     |
| Agent hook handlers and hook manifests                                                                                      | Batch E handoff 11                                                                          | R5     |
| CLI and MCP query results                                                                                                   | Batch E handoff 12                                                                          | R6     |
| Language server robustness                                                                                                  | Batch E handoff 20                                                                          | R7     |
| No assertions in Rust, enforced by lint                                                                                     | Batch E handoff 21                                                                          | R8     |
| Tests that pass without proving their claim                                                                                 | Batch E handoff 19                                                                          | R9     |
| Self-diagnostics gate checks five of seven lists; release script and tooling                                                | Batch D handoff 3, batch E handoff 17                                                       | N1     |
| CI and release workflows, including the script injection                                                                    | Batch E handoff 18                                                                          | N2     |
| Benchmark, receipt and oracle scripts                                                                                       | Batch E handoff 16                                                                          | N3     |
| Docs-site components show unmeasured or ungraded values                                                                     | Batch E handoff 14                                                                          | N4     |
| Image, card and video generators; the Rust example                                                                          | Batch E handoff 15                                                                          | N5     |
| Docs and repository text that claim more than the engine does                                                               | Batch E handoff 13                                                                          | N6     |
| React Compiler fallback and the intermittent docs-build failure                                                             | Batch E handoffs 4 and 5                                                                    | N7     |
| Project feedback hooks and path-scoped rules                                                                                | Batch B handoff 6                                                                           | I1     |
| Timings measured on a busy machine; oracle measured by an older binary                                                      | Batch A handoff 4, batch B handoff 7, batch D handoff 7                                     | M1     |
| Push `master` and follow CI                                                                                                 | Batch A handoff 2, batch B handoff 4, batch D handoff 6                                     | M2     |
| v0.4.0 release                                                                                                              | User, 2026-12-10, "Cut v0.4.0 last (Recommended)"                                           | M3     |
| Stop parsing SQL                                                                                                            | User, 2026-12-10, "Remove SQL parsing (Recommended)"                                        | S1     |
| Finish `verifier-findings` T12 and T15 when quotas return                                                                   | Batch E handoff 7                                                                           | M4     |

## Governing instructions

- `~/.claude/AGENTS.md` and its rules, in particular [`verification.md`](../../../../../.claude/rules/verification.md) (checks, commits, CI), [`approvals.md`](../../../../../.claude/rules/approvals.md), [`research.md`](../../../../../.claude/rules/research.md), [`no-silent-failures.md`](../../../../../.claude/rules/no-silent-failures.md), [`typescript.md`](../../../../../.claude/rules/typescript.md), [`ci.md`](../../../../../.claude/rules/ci.md), [`claude-code-hooks.md`](../../../../../.claude/rules/claude-code-hooks.md) and [`agent-instructions.md`](../../../../../.claude/rules/agent-instructions.md).
- `~/.gemini/config/AGENTS.md`, Constraints 1–16 and the output format. The verifier in M4 judges by it.
- The repository [`AGENTS.md`](../../../AGENTS.md). It is itself under audit: its line on where Hermes installs from is wrong (K1).

## Constraints specific to this plan

- One session writes a given file at a time, and one session at a time runs `cargo`, because every session shares this checkout and its `target/` directory. The user's rule "NO WORKTREES. ALL WORK MUST BE BROUGHT TO THE CURRENT ACTIVE BRANCH" (`~/.claude/AGENTS.md`, "One checkout") overrides Claude Code's advice to give each parallel session its own checkout (`code.claude.com/docs/en/best-practices.md`, "Run sessions in parallel").
- A figure on a page, card or video comes from a generated data file or a same-run measurement of what it names, and an accuracy figure names its ground truth (`~/.gemini/config/AGENTS.md` Constraints 1 and 16).
- The self-diagnostics gate fails on every finding list the diagnostics schema declares. It is not narrowed to pass (`~/.gemini/config/AGENTS.md` Constraint 4 and edge case 3). Its one finding, `sqlparser` 0.64 rejecting the `symbols_fts` statement in `src/schema.sql`, goes away at its root in S1, which stops parsing SQL (user, 2026-12-10).
- Claude does not write `.claude/settings.json` in this repository. The user writes it (`~/.claude/settings.json` deny rule `Edit(//**/.claude/settings.json)`; `~/.claude/hooks/AGENTS.md`). I1 is the only task that needs it.
- No paid run happens outside M4.
- Each commit uses `git commit --only` on the task's paths, as `verification.md` says. Nothing is pushed before M2.

## Execution order

Tasks in one wave may run in parallel only when their owner paths are disjoint and at most one of them runs `cargo`.

1. P1, K1, R1, N1, N3, N4, N7.
2. R2, R3, R4, R5, R6, R7, one at a time (each runs `cargo`), beside the wave-1 TypeScript tasks.
3. K2, N2, N5, then R8, then R9.
4. N6, then I1.
5. S1 (stop parsing SQL), then M1, then M2, then M3 and M4 (waits on quotas).

## First action

Read this file, [TASKS.md](TASKS.md) and [CONTEXT.md](CONTEXT.md). Run `git status --short`, `git log --oneline -10` and `git rev-list --left-right --count origin/master...master`, and confirm that `HEAD` is at or after `1a9f62a`. If other commits arrived, read each one's diff before building on a fact it touches. Then start P1 and K1.

The session that wrote this plan stops after committing it, so the executing session is the only writer.

## Completion

Every task in [TASKS.md](TASKS.md) is `completed`, or M4 alone is pending with its dated quota as the blocker. The final reply uses the four `OUTPUT_FORMAT` sections of `~/.gemini/config/AGENTS.md`.
