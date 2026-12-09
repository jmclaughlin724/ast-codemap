# ast-codemap (Antigravity Plugin)

MCP server (`mcp_config.json`) and skill (`skills/ast-codemap/SKILL.md`) for [ast-codemap](https://jmclaughlin724.github.io/ast-codemap).

Install with:

```sh
agy plugin install ./antigravity/ast-codemap
```

> Antigravity shell hooks (`hooks.json`) are intentionally omitted because `https://antigravity.google/schemas/v1/hooks.json` returns HTTP 404 and Antigravity's shell-hook protocol fails open on non-zero exit / non-protojson output. Use the Antigravity Python SDK (`google-antigravity`) for fail-closed hook policies or invoke `codemap` directly via MCP/CLI.
