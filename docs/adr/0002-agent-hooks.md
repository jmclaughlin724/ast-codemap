# ADR-0002: Budgets and failure handling of the agent hooks that codemap ships

## Status

Accepted, 2026-12-11.

## Code

`src/hooks.rs`

## Context

`codemap hook --agent <claude|codex|antigravity> <action>` handles the lifecycle hooks of three agents. [`.claude/rules/hooks.md`](../../.claude/rules/hooks.md) owns the hook matchers, the full re-sync after a tool that names no file, the Codex `apply_patch` tool name and the Antigravity exit status.

## Decisions

- Every note stays under 10,000 characters (`CONTEXT_LIMIT`), which is Claude Code's limit for `additionalContext` (hooks reference, "JSON output"). `bounded` and `joined` split lines cleanly (`bounded_text`) and truncate oversized single lines with `... (truncated)` so long single-line notes stay bounded rather than being silently dropped.
- `SessionStart` uses a smaller budget of 2,400 characters, about 500 tokens (`SESSION_START_LIMIT`), so the first turn's context stays small. It lists at most 6 manifests (`SESSION_START_MAX_MANIFESTS`); `project_info` returns the rest.
- Outside a git work tree, or without `.codemap.toml` or `.codemap/config.toml`, a handler prints nothing. A config file that does not parse gives `Configured::InvalidConfig`, which the hook reports. A broken config file then degrades each hook instead of failing every tool call (`configured`).
- `hook_seen` keeps the newest 10,000 rows (`HOOK_SEEN_ROWS`), because a session that ends without `SessionEnd` leaves its rows.
- A hook input is parsed as the generated type of the event that its action handles (`parse`), so an input for another event or a malformed input is an error.
- Codex `PreToolUse` resolves the repository root from `workspace_cwd` before `cwd`, decodes `apply_patch` `tool_input` via the schema-generated `CodexApplyPatchToolInput` (`schemas/codex-tools.ts`, `schemas/codex-tools.schema.json`) rather than hand-written or untyped JSON indexing, and opens the SQLite store strictly read-only (`Repo::discover_readonly` -> `Store::open_readonly` with SQLite URI `?mode=ro&immutable=1` fallback when `-wal` is absent or empty) with zero `.codemap/` creation, `sync()`, or `hook_seen` writes when `review_only: true`.
- Antigravity `PostToolUse` accepts both single-edit (`Target`/`Replacement`) and multi-edit (`Edits`) `edit_file` payloads (plus `rootConversationId` and `result`), emits typed `AntigravityPostToolUseOutput`, queues newly introduced diagnostics and `InvalidConfig` / internal `PostEdit` errors (falling back to `AntigravityCommonInput` if `toolCall` fails to parse) in `<artifactDir>/scratch/codemap-post-edit.txt` (falling back to the `meta` table key `antigravity_post_edit:<conversation_id>` via `discover_writable_db` when `artifactDirectoryPath` is absent), and `PostInvocation` drains them atomically (under an exclusive sidecar lock + rename on scratch files, or via `discover_existing_db` without creating `.codemap/`) and delivers them to the model via `injectSteps` (`systemMessage`).
- Shipped plugin `hooks.json` manifests are generated from a single source (`scripts/generate-plugin-hooks.mts`) validated against upstream schemas (`@anthropic-ai/claude-agent-sdk` `Settings['hooks']`, `openai/codex` `config.schema.json` `HooksToml`/`HookHandlerConfig`/`HookFailurePolicy`, and `schemas/antigravity-hooks.ts`). `PreToolUse` stays fail-open so an advisory indexer error does not block file edits, while synchronous `PostToolUse` sets `onFailure: "block"` on Claude Code and Codex so hook crashes/timeouts surface to the model rather than failing silently; `onFailure` is omitted on async hooks, `SessionEnd`, `SessionStart`, `FileChanged`, and Antigravity (where `hooks.json` has no `onFailure` field). Codex uses exact literal tool matchers (`apply_patch`, `Bash`) per `matcher.rs:15-19` and anchored regex (`^mcp__.*$`) only for dynamic MCP tool names. On Claude Code, `SessionEnd` declares `timeout: 3`, though Claude Code caps plugin `SessionEnd` hooks at 1.5s unless `CLAUDE_CODE_SESSIONEND_HOOKS_TIMEOUT_MS` is set.
- `SessionStart` ranks `Most depended-on files` by direct importer count descending (tie-broken by PageRank) and tailors its fallback tool guidance per `HookAgent` so Codex and Antigravity sessions are never pointed to Claude-only `Grep/Glob` or `LSP` tools.
