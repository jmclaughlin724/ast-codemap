# ADR-0013: MCP server, CLI and output budgets

## Status

Accepted, 2026-12-11.

## Code

`src/mcp.rs`, `src/render.rs`, `src/main.rs`

## Context

Every query serves three surfaces: an MCP tool, the CLI's `--json` output and the CLI's text output. An agent pays for each character that a tool returns.

## Decisions

- Each query in `src/render.rs` returns one serializable type. That type is the MCP tool's structured output, the CLI's `--json` output and, through `Display`, the CLI's text output.
- Every MCP tool is read-only (`readOnlyHint`), so Claude Code may run calls in parallel. It returns structured output with an output schema and reports a failure as a tool error (`isError`) that Claude can act on. `src/mcp.rs` attaches a `schemars::transform::RecursiveTransform` via `rmcp`'s `#[tool(input_schema = ..., output_schema = ...)]` that rewrites nullable type arrays (`type: [T, "null"]`) to `anyOf` and strips non-standard `uint*` formats while preserving `minimum: 0`, so `@modelcontextprotocol/inspector --strict` passes with `0 errors, 0 warnings` (`scripts/check-mcp-inspector.mts`).
- `file_context.direct_dependents` counts only propagating edges (excluding non-propagating Rust `ImportKind::Mod`), matching `repo_map.importers` and guaranteeing `direct_dependents <= transitive_dependents`. `FileContext::tests` lists covering test files reachable through the import graph (plus the file itself when it contains inline tests), never unimported same-stem files.
- The CLI keeps output under 50,000 characters by default (`DEFAULT_MAX_CHARS`), because Claude Code saves a longer MCP text result to a file instead of showing it (Claude Code MCP docs, "MCP output limits").
- Over MCP, `repo_map` defaults to 10,000 characters and 15 files, the other tools to 16,000 characters, and a caller's `max_chars` is capped at 25,000, so one call cannot flood the context.
- `repo_map` trims one file's skeleton at a line boundary, so one large types file cannot starve the lower-ranked hubs. It sets `omitted_files` before it measures the remaining budget, so a longer number cannot push the final JSON past the limit.
- A path filter that cannot apply is an error that names the input. It never widens to the whole repository.
- `symbol_search` lists exact name matches first, then matches in non-generated files, then exported definitions, then by BM25 rank.
- The CLI text output drops a directory prefix that at least 60% of four or more paths share when it is at least 15 characters long, so a long monorepo prefix is not repeated on every line.
- The MCP server takes its default repository from `CODEMAP_PROJECT_DIR` or `CLAUDE_PROJECT_DIR`, then from the working directory. Codex sets no project-directory variable and starts a plugin's server in `PLUGIN_ROOT` (`codex-mcp`, `agent_plugin_config.rs`), so a Codex caller passes `repo`.
- The MCP server keeps one history lock per repository, so a cold history walk in one repository does not hold up another.
- A closed stdout, as in `codemap map | head`, ends the output and not the command.
