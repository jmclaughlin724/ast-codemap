# ADR-0001: The project's Claude Code hooks run the repository's own commands

## Status

Accepted, 2026-12-11. Amended 2026-12-15: the repository registers no `Stop` hook.

## Code

`.claude/hooks/`

## Context

The hooks in `.claude/hooks/` give Claude feedback on the files it edits in this repository. [`.claude/rules/hooks.md`](../../.claude/rules/hooks.md) owns how to add an action and who writes `.claude/settings.json`.

## Decisions

- An action runs the repository's own command (`lint`, `format`) through `runCommand` in `commands/process.mts`, which returns separate `stdout` and `stderr` streams so stderr notices never corrupt JSON parsing on stdout. `PostToolUse/lint.mts` filters edited paths to JS/TS/JSX/TSX/Astro extensions so Oxlint never runs on `.rs` edits.
- After a Bash command, the `lint` and `format` actions take their files from `tool_response.bashEditDiff.changedFiles`, the list Claude Code records of what the command changed under the repository (hooks reference, "PreToolUse input", "Bash"). The pinned Agent SDK's `BashOutput` does not declare the field, so `scripts/report-types.ts` declares `BashToolResponse`, generated into `schemas/reports/claude-bash-response.schema.json` and validated through `validateBashToolResponse` from `scripts/validators.mts`; a response that breaks it is a `crashed` finding. Claude Code records the list in every permission mode only when the `bashEditDiffEnabled` setting, which only user, flag or policy settings can turn on, is set; otherwise it records it only in auto and `bypassPermissions` modes (`sdk.d.ts`, `bashEditDiffEnabled`). A command with no list gets no check. The reference calls the list best effort ("Use the list to find what to review, not to enforce a policy"), which is how these actions use it: they fix and report, and CI's `lint` and `format:check` still gate the merge. The actions skip a listed file that no longer exists, because it was deleted.
- The `format` action sends a `.rs` file to `rustfmt` with the edition that `cargo metadata` resolves for its crate (parsed from `stdout` only and validated against `schemas/reports/cargo-metadata.schema.json`). It does not run `cargo fmt`, because `cargo fmt` formats every file of the crate, including the edits of other sessions. `rustfmt` without an edition parses with the 2015 edition and refuses a let chain ("let chains are only allowed in Rust 2024 or later", rustfmt 1.11.0 on `src/inventory.rs`). The let-chain case in `PostToolUse/format.cases.mts` fails unless the edition reaches `rustfmt`.
- `generate.mts` writes `registry.generated.mts`, the static imports of every action. `render.mts` then runs in a new process, so it imports the registry that the first step wrote.
- `protocol/event.mts` imports the shared `ajvDraft07` and `validateBashToolResponse` from `scripts/validators.mts` rather than constructing a duplicate `Ajv` instance, keeping `scripts/validators.mts` as the single schema-compilation owner ([ADR-0007](0007-generated-types.md)). Each generated runner imports its event's codec, `validate<Event>HookInput`, by name from `scripts/validators.mts`, and no object bundles the codecs (user, 2026-12-15: "NO RE-EXPORTS. NO SHIMS. NO CASTS. NO BACKWARDS COMPATIBILITY. DIRECT IMPORTS ONLY.").
- A case feeds its event to the generated runner in a new `node` process, with the event JSON on stdin, as Claude Code does (`feed/runner.mts`). A case then proves what the registered command prints, not only what an action returns.
- `run` in `protocol/event.mts` turns an action that throws into one `crashed` finding, so the other actions of the event still report.
- `respond` prints `decision: "block"` with every finding in `reason`, cut to 10,000 characters, which is Claude Code's limit for text that a hook adds (hooks reference, "Add context for Claude"). On `PostToolUse` the reason appears beside the tool result.
- `render.mts` writes no `onFailure` for `Stop`, `SubagentStop`, `TaskCompleted` and `TeammateIdle` (`NO_ON_FAILURE`), because the field has no effect on these events (hooks reference, "Block the action when a hook fails").
- The repository registers no `Stop` hook for Claude Code or Antigravity (user, 2026-12-15: "remove the global stop hook. this is causing more problems than solutions."). A turn-end check runs on the whole shared checkout, so one session's unfinished edit blocked every other session's turn. CI runs the checks that the `Stop` runner ran: `cargo clippy` (`.github/workflows/ci.yml`), `typecheck`, `check:deps`, `check:oxcgen`, `check:policy`, `check:repository` (which runs `check:plugin-hooks:manifests`) and `check:hooks` (which runs `hooks:generate -- --check`).
- A tool event times out after 60 s (`TOOL_EVENT_TIMEOUT`) instead of the 600 s default (hooks reference, "Timeouts"). One lint or format of a file takes less than a second and the type check takes a few seconds, so the default would hold a hung tool for ten minutes.
- `render.mts` also generates `.claude/hooks/antigravity/index.mts` and `.agents/hooks.json` (validated against `validateAntigravityHooksManifest`) from the exact same `EVENTS` action list so Antigravity sessions run the repository's `PostToolUse` checks (`edit_file`, `write_file` literal matchers) without duplicate registrations. Because Antigravity ignores non-zero hook exits and rejects unknown `PostToolUse` output keys, the Antigravity runner always exits `0`, emits `{}` on `PostToolUse`, and queues remaining `PostToolUse` findings per `conversationId` for `PostInvocation` `injectSteps` (`systemMessage`).
- `.githooks/pre-commit` (installed via `npm run hooks:install`) runs staged-change formatting, lint, typecheck, and hook-manifest checks locally before commit without relying on an agent harness.
