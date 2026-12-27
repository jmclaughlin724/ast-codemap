# ADR-0013: MCP server, CLI and output budgets

## Status

Accepted, 2026-12-11.

## Code

`src/mcp.rs`, `src/render.rs`, `src/main.rs`

## Context

Every query serves three surfaces: an MCP tool, the CLI's `--json` output and the CLI's text output. An agent pays for each character that a tool returns.

## Decisions

- Each query in `src/render.rs` returns one serializable type. That type is the MCP tool's structured output, the CLI's `--json` output and, through `Display`, the CLI's text output.
- Query tools are read-only; `hook_evaluate` can update finding receipts. Tools return structured output with an output schema and report failures as tool errors (`isError`). `src/mcp.rs` applies `schemars::transform::RecursiveTransform` to rewrite nullable type arrays (`type: [T, "null"]`) to `anyOf` and strip non-standard `uint*` formats while preserving `minimum: 0`. `cargo test -p xtask --locked -- mcp_tool_schemas_have_no_nullable_type_arrays_or_nonstandard_formats` checks portability, not the independent [strict Inspector run](0015-real-world-oracles.md#independent-mcp-client).
- `file_context.direct_dependents` counts only propagating edges (excluding non-propagating Rust `ImportKind::Mod`), matching `repo_map.importers` and guaranteeing `direct_dependents <= transitive_dependents`. `FileContext::tests` lists covering test files reachable through the import graph (plus the file itself when it contains inline tests), never unimported same-stem files.
- The CLI keeps output under 50,000 characters by default (`DEFAULT_MAX_CHARS`), because Claude Code saves a longer MCP text result to a file instead of showing it (Claude Code MCP docs, "MCP output limits").
- Over MCP, `repo_map` defaults to 10,000 characters and 15 files, the other tools to 16,000 characters, and a caller's `max_chars` is capped at 25,000, so one call cannot flood the context.
- `repo_map` trims one file's skeleton at a line boundary, so one large types file cannot starve the lower-ranked hubs. It sets `omitted_files` before it measures the remaining budget, so a longer number cannot push the final JSON past the limit.
- A path filter that cannot apply is an error that names the input. It never widens to the whole repository.
- The 0.6 impact output requires `selection_complete`. The 0.5.7 schema accepts extra fields, but its server does not send this one. Consumers talking to both must treat a missing value as unknown, never as `true`. Rust struct literals and exhaustive patterns must account for the new field. Classify Rust source compatibility separately from JSON acceptance.
- `impact` expands explicit directories against the synchronized inventory, without traversing symbolic links. Overlapping selections count a file once. `selection_complete` reports graph coverage of the full selection before pagination; `coverage_complete` describes index health. Unresolved selections stay in `changed_not_indexed` and cannot establish zero impact.
- `symbol_search` lists matches in non-generated files first, then exact name matches, exported definitions, and BM25 rank.
- The CLI text output drops a directory prefix that at least 60% of four or more paths share when it is at least 15 characters long, so a long monorepo prefix is not repeated on every line.
- The MCP server takes its default repository from `CODEMAP_PROJECT_DIR` or `CLAUDE_PROJECT_DIR`, then from the working directory. Codex sets no project-directory variable and starts a plugin's server in `PLUGIN_ROOT` (`codex-mcp`, `agent_plugin_config.rs`), so a Codex caller passes `repo`.
- The MCP server keeps one history lock per repository, so a cold history walk in one repository does not hold up another.
- A closed stdout, as in `codemap map | head`, ends the output and not the command.
