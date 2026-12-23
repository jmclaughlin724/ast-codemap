---
paths:
  - "src/hooks.rs"
  - "src/hooks/**"
  - "claude/ast-codemap/hooks/**"
  - "codex/ast-codemap/hooks/**"
  - "antigravity/ast-codemap/**"
  - "hermes/ast-codemap/**"
  - "schemas/*hooks*"
  - "docs/hooks.mdx"
  - ".claude/hooks/**"
---

# Hooks

## Shipped plugins

Use [host registrations](../../docs/hooks.mdx#shipped-plugin-hook-registrations) and generated wire types. Read matchers, dispatch, timeouts and failure settings from the packaged manifests. Test shared policy on every affected host. No `Stop` or `SubagentStop` checks against a shared checkout.

- **Before writes:** explicitly match direct edits and indirect writes through shell, MCP and delegated tools. Reject unknown targets. Evaluate the complete ordered overlay under [shared policy](../../docs/adr/0002-agent-hooks.md#decisions), even without boundaries. Keep valid config repair possible when invalid config blocks other writes. Return the native refusal and identify the canonical owner. No rule exemptions.
- **After tools:** sync actual disk changes. Report new findings and required target diagnostics, including failure feedback. Post-tool decisions cannot undo a write.
- **Claude:** keep dynamic `FileChanged` watches unfiltered at registration. Filter `file_path` in the handler. Update history only for Git HEAD changes. Ignore unrelated paths without opening the index. Do not resend unchanged watch sets on `CwdChanged`.
- **Antigravity:** return typed JSON with status zero, including `deny`. Preserve conversation-scoped atomic queues, first-invocation gating, compaction reset and once-only `injectSteps` delivery. Match Codex MCP server values without `type`. Validate with `agy plugin validate antigravity/ast-codemap --strict`.
- **Hermes:** use the native plugin and return `block` from `pre_tool_call` on denial.

Run `cargo test -p xtask --locked -- hook_manifests_cover_mcp_tools_and_codex_limits` and affected CLI cases, including `claude_file_changed_filters_paths_and_cwd_changed_skips_same_repo` for watch changes. Matcher checks do not prove payload or event parity.

## Project hooks

Keep one named action per `.claude/hooks/<Event>/<action>.mts`. `generate.mts` and `render.mts` own runners, cases, manifests and the [action table](../hooks/ACTIONS.generated.md). Run `npm run check:hooks`. Leave settings, activation and permissions under user control.

Project post-write formatting and lint are not enforcement. Preserve unreadable Antigravity queues and store diagnostics independently. Reject staged scratch files without deleting them.
