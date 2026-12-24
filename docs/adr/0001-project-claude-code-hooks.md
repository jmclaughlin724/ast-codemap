# ADR-0001: The project's Claude Code hooks run the repository's own commands

## Status

Accepted, 2026-12-11. Amended 2026-12-15: the repository registers no `Stop` hook. Amended 2026-12-23: JavaScript, TypeScript, Astro and document files belong to the Oxcgen plugin.

## Code

`.claude/hooks/`

## Context

The project’s `PostToolUse` hooks give Claude feedback after a write. [Project hook guidance](../../.claude/rules/hooks.md) distinguishes generated artifacts from user-controlled settings and activation.

## Decisions

- These hooks cover only what is specific to this repository: Ruff on Python (`lint`) and `rustfmt` on Rust (`format`). The Oxcgen plugin lints and formats every other file type. Matching hooks run in parallel and Claude Code keeps a plugin's copy separate (hooks reference), so a second linter here would race the plugin for the same file. A clone without the plugin gets no edit-time check on those files; CI's `lint` and `format:check` still gate the merge.
- An action runs its command through `runCommand` in `commands/process.mts`, which returns separate `stdout` and `stderr` streams so stderr notices never corrupt JSON parsing on stdout.
- After a Bash command, the `lint` and `format` actions take their files from `tool_response.bashEditDiff.changedFiles`, the list Claude Code records of what the command changed under the repository (hooks reference, "PreToolUse input", "Bash"). The pinned Agent SDK's `BashOutput` does not declare the field, so `schemas/reports/claude-bash-response.schema.json` defines the response. A failed validation is a `crashed` finding. Claude Code records the list in every permission mode only when the `bashEditDiffEnabled` setting, which only user, flag or policy settings can turn on, is set; otherwise it records it only in auto and `bypassPermissions` modes (`sdk.d.ts`, `bashEditDiffEnabled`). A command with no list gets no check. The reference calls the list best effort ("Use the list to find what to review, not to enforce a policy"), which is how these actions use it: they fix and report, and CI's `lint` and `format:check` still gate the merge. The actions skip a listed file that no longer exists, because it was deleted.
- The `format` action sends a `.rs` file to `rustfmt` with the edition that `cargo metadata` resolves for its crate (parsed from `stdout` only and validated against `schemas/reports/cargo-metadata.schema.json`). It does not run `cargo fmt`, because `cargo fmt` formats every file of the crate, including the edits of other sessions. `rustfmt` without an edition parses with the 2015 edition and refuses a let chain ("let chains are only allowed in Rust 2024 or later", rustfmt 1.11.0 on `src/inventory.rs`). The let-chain case in `PostToolUse/format.cases.mts` fails unless the edition reaches `rustfmt`.
- `generate.mts` writes `registry.generated.mts`, the static imports of every action. `render.mts` then runs in a new process, so it imports the registry that the first step wrote.
- `protocol/event.mts` and the generated runners import validators by name from `schema-validation.mts`, the single schema-compilation owner ([ADR-0007](0007-generated-types.md)). No object bundles the codecs (user, 2026-12-15: "NO RE-EXPORTS. NO SHIMS. NO CASTS. NO BACKWARDS COMPATIBILITY. DIRECT IMPORTS ONLY.").
- A case feeds its event to the generated runner in a new `node` process, with the event JSON on stdin, as Claude Code does (`feed/runner.mts`). A case then proves what the registered command prints, not only what an action returns.
- `run` in `protocol/event.mts` turns an action that throws into one `crashed` finding, so the other actions of the event still report.
- `respond` prints `decision: "block"` with every finding in `reason`, cut to 10,000 characters, which is Claude Code's limit for text that a hook adds (hooks reference, "Add context for Claude"). On `PostToolUse` the reason appears beside the tool result.
- `render.mts` writes no `onFailure` for `Stop`, `SubagentStop`, `TaskCompleted` and `TeammateIdle` (`NO_ON_FAILURE`), because the field has no effect on these events (hooks reference, "Block the action when a hook fails").
- No checkout-wide `Stop` hooks. A turn must not block on another session’s unfinished edits.
- A tool event times out after 60 s (`TOOL_EVENT_TIMEOUT`) instead of the 600 s default (hooks reference, "Timeouts"). One lint or format of a file takes less than a second, so the default would hold a hung tool for ten minutes.
- `render.mts` also generates `.claude/hooks/antigravity/index.mts` and `.agents/hooks.json` (validated against `validateAntigravityHooksManifest`) from the exact same `EVENTS` action list so Antigravity sessions run the repository's `PostToolUse` checks (`edit_file`, `write_file` literal matchers) without duplicate registrations. Because Antigravity ignores non-zero hook exits and rejects unknown `PostToolUse` output keys, the Antigravity runner always exits `0`, emits `{}` on `PostToolUse`, and queues remaining `PostToolUse` findings per `conversationId` for `PostInvocation` `injectSteps` (`systemMessage`).
- Pre-commit rejects scratch paths and partially staged plugin registrations. Pre-push checks refs against the checked-out commit. CI owns repository verification.
