# ast-codemap (Antigravity Plugin)

MCP server (`mcp_config.json`), always-on rule (`rules/AGENTS.md`), lifecycle hooks (`hooks.json`), and skill (`skills/ast-codemap/SKILL.md`) for [ast-codemap](https://jmclaughlin724.github.io/ast-codemap).

Install with:

```sh
agy plugin install ./antigravity/ast-codemap
```

## Hooks

`hooks.json` registers five hooks. All five run `./scripts/codemap hook --agent antigravity <action>` from the plugin root and act only in a configured Git or non-Git work tree that has a `.codemap.toml` (or `.codemap/config.toml`).

- `ast-codemap-session` (`SessionStart`): refreshes the index, injects a system message that describes the repository (hub files, import cycles, boundary violations, and project manifests), and seeds `PreInvocation` state.
- `ast-codemap-pre-invocation` (`PreInvocation`): debounces per conversation (`invocationNum == 0` for turn-start work), refreshes orientation after compaction or `HEAD`/config changes, injects context for tracked repo paths referenced in `lastUserInput`, and drains any queued notes via `injectSteps` `systemMessage`.
- `ast-codemap-pre-edit` (`PreToolUse`, one group each for `edit_file`, `write_file`, `run_command`, `call_mcp_tool`, and `^mcp_.*$`): returns `{"decision":"deny","reason":"..."}` on invalid proposed `.codemap.toml` or newly introduced `[[boundaries]]` violations across TypeScript/JavaScript, Rust, Python, and Go (from `edit_file`, `write_file`, literal shell writes, or MCP content), and otherwise queues deduplicated blast-radius/owner/test/co-change notes for targeted repo files (staying silent on read-only commands and read-only or codemap MCP calls) and returns `{"decision":"allow"}`.
- `ast-codemap-post-edit` (`PostToolUse`, one group each for the `edit_file`, `write_file`, `run_command`, and `call_mcp_tool` matchers, and one for eager MCP tools, `^mcp_.*$`): re-indexes direct, shell, and MCP target files (accepting both single-edit and multi-edit `edit_file` `Edits` payloads), queues newly introduced import or boundary diagnostics, and re-syncs the work tree for any unnamed side-effect writes.
- `ast-codemap-post-invocation` (`PostInvocation`): drains queued `PreToolUse` blast-radius notes and `PostToolUse` edit diagnostics for the conversation and delivers them via `injectSteps` `systemMessage` so they reach the model visibly.

`mcp_config.json` is the repository's `mcp.json` without each server's `type`, which `agy plugin validate --strict` refuses. `npm run test:contracts` compares it with the Codex configuration.

The hook always exits `0` and prints strict protojson-compatible JSON, reporting its own failure in the `SessionStart`, `PreInvocation`, or `PostInvocation` `systemMessage` (falling back to stderr only if `PreToolUse` or `PostToolUse` fails before queueing). A failure before the hook prints its reply is not visible, because the [plugin guide](https://antigravity.google/docs/build-plugins.md) says "Any non-zero exit code is logged as a hook execution error and ignored (failing open)". That covers a launcher that finds no `codemap` binary, a crash, and a hook that passes its `timeout`.
