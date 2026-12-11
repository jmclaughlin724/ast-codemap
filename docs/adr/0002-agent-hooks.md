# ADR-0002: Budgets and failure handling of the agent hooks that codemap ships

## Status

Accepted, 2026-12-11.

## Code

`src/hooks.rs`

## Context

`codemap hook --agent <claude|codex|antigravity> <action>` handles the lifecycle hooks of three agents. [`.claude/rules/hooks.md`](../../.claude/rules/hooks.md) owns the hook matchers, the full re-sync after a tool that names no file, the Codex `apply_patch` tool name and the Antigravity exit status.

## Decisions

- Every note stays under 10,000 characters (`CONTEXT_LIMIT`), which is Claude Code's limit for `additionalContext` (hooks reference, "JSON output"). `bounded` and `joined` stop before a note passes its budget.
- `SessionStart` uses a smaller budget of 2,400 characters, about 500 tokens (`SESSION_START_LIMIT`), so the first turn's context stays small. It lists at most 6 manifests (`SESSION_START_MAX_MANIFESTS`); `project_info` returns the rest.
- Outside a git work tree, or without `.codemap.toml` or `.codemap/config.toml`, a handler prints nothing. A config file that does not parse gives `Configured::InvalidConfig`, which the hook reports. A broken config file then degrades each hook instead of failing every tool call (`configured`).
- `hook_seen` keeps the newest 10,000 rows (`HOOK_SEEN_ROWS`), because a session that ends without `SessionEnd` leaves its rows.
- A hook input is parsed as the generated type of the event that its action handles (`parse`), so an input for another event or a malformed input is an error.
