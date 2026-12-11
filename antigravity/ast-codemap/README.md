# ast-codemap (Antigravity Plugin)

MCP server (`mcp_config.json`), lifecycle hooks (`hooks.json`) and skill (`skills/ast-codemap/SKILL.md`) for [ast-codemap](https://jmclaughlin724.github.io/ast-codemap).

Install with:

```sh
agy plugin install ./antigravity/ast-codemap
```

## Hooks

`hooks.json` registers two hooks. Both run `./scripts/codemap hook --agent antigravity <action>` from the plugin root and act only in a git work tree that has a `.codemap.toml` (or `.codemap/config.toml`).

- `ast-codemap-session` (`SessionStart`): refreshes the index and injects a system message that describes the repository: hub files, import cycles, boundary violations and project manifests.
- `ast-codemap-post-edit` (`PostToolUse`, one group each for the `edit_file`, `write_file`, `run_command` and `call_mcp_tool` matchers, and one for eager MCP tools, `^mcp_.*$`): re-indexes the edited file, or the whole work tree after a command or an MCP tool call, whose input names no file. Antigravity defines no output for `PostToolUse` except `{}`, so the hook writes the import problems that the edit added to stderr.

`mcp_config.json` is the repository's `mcp.json` without each server's `type`, which `agy plugin validate --strict` refuses; `npm run release:prepare` writes it.

The hook always exits `0` and prints JSON, and it reports its own failure: in the `SessionStart` system message, and on stderr for `PostToolUse`. A failure before the hook prints its reply is not visible, because the [plugin guide](https://antigravity.google/docs/build-plugins.md) says "Any non-zero exit code is logged as a hook execution error and ignored (failing open)". That covers a launcher that finds no `codemap` binary, a crash, and a hook that passes its `timeout`.
