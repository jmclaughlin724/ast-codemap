---
paths:
  - "src/hooks.rs"
  - "claude/ast-codemap/hooks/**"
  - "codex/ast-codemap/hooks/**"
  - "antigravity/ast-codemap/**"
  - "schemas/*hooks*"
  - "docs/hooks.mdx"
  - ".claude/hooks/**"
---

# Hooks

## The agent hooks `codemap` ships

- `codemap hook --agent <claude|codex|antigravity> <action>` reads each agent's own wire format. The manifests are `claude/ast-codemap/hooks/hooks.json` (Claude Code), `codex/ast-codemap/hooks/hooks.json` (Codex) and `antigravity/ast-codemap/hooks.json` (Antigravity).
- Name the tools in every edit-hook matcher, because each agent runs a group without a matcher on every tool call. The pre-edit hook runs for the tools whose input names the file: Claude Code `Edit|Write|NotebookEdit`, and Codex `^apply_patch$` (Codex reports every file edit as `apply_patch`). The post-edit hook also runs for every tool that can write a file without naming it, and re-syncs the whole index after it: Claude Code `Bash|PowerShell|Monitor` and every MCP tool but codemap's own; Codex `^Bash$` and `^mcp__.*$`; Antigravity `run_command`, `call_mcp_tool` and `^mcp_.*$`. Give a new agent or tool that can write files a post-edit matcher. Claude Code reads a matcher of plain names as a list of exact names; Codex and Antigravity read a regular expression, so anchor a pattern, and give each Antigravity tool its own group with its literal name, with a pattern only for eager MCP tools. In Codex and Antigravity, let the post-edit hook re-sync after codemap's own MCP calls too, because neither agent gives those tools a fixed name to exclude ([`docs/hooks.mdx`](../../docs/hooks.mdx)). Check: `cargo test --test cli hook_manifests_cover_mcp_tools_and_codex_limits`.
- `antigravity/ast-codemap/mcp_config.json` is `mcp.json` without each server's `type`, which `agy plugin validate --strict` refuses; `release:prepare` writes it, and `npm run check:plugin-copies` checks it.
- Antigravity ignores a hook that exits nonzero, so the Antigravity handler always exits `0` with JSON and reports its own failure: in the `SessionStart` `injectSteps` system message, and on stderr for `PostToolUse`, whose only documented output is `{}`.
- Antigravity runs a plugin hook with the plugin root as its working directory, so its commands use `./scripts/codemap`. Codex and Claude Code use `$PLUGIN_ROOT` and `${CLAUDE_PLUGIN_ROOT}`.
- No manifest names a `scripts/codemap.cmd`: Codex runs `codemap.ps1` through `commandWindows`, and every other manifest runs `scripts/codemap`. Add a `.cmd` launcher only together with a manifest that runs it.

## This repository's own Claude Code hooks

- `.claude/hooks/<Event>/<action>.mts` holds one action each, exported as one object named after its file; [`ACTIONS.generated.md`](../hooks/ACTIONS.generated.md) lists what each decides. Change an action, then run `npm run hooks:generate`, which writes each event's runner, the case list and the action table from the actions, because a hand-kept registration drifts from them.
- Only the user writes `.claude/settings.json`, with `npm run hooks:generate -- --write-settings`, because a deny rule refuses Claude's edits there. Check: `npm run check:hooks` (the generator's check mode, then each case fed to its runner as Claude Code feeds it).
