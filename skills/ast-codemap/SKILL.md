---
name: ast-codemap
description: Use the ast-codemap MCP tools or codemap CLI to learn a repository's structure and change risk before exploring or editing it - which files matter most, where symbols are defined, what imports a file, what a change affects, its tests, owners, files that usually change with it, import cycles and boundary violations, and project scripts. Use LSP tools instead for symbol references, call hierarchy, types, and type errors.
---

# ast-codemap

ast-codemap keeps a local SQLite index of a git work tree built with deterministic Oxc/tree-sitter AST parsing and `oxc_resolver` module resolution (TypeScript, JavaScript, Rust, Python, and Go), plus metadata, CODEOWNERS, and commit history for every non-ignored file (including SQL, docs, glossaries, schemas, and configs) in the work tree's `.codemap/` directory. It activates in repositories that have a `.codemap.toml` at the root (`codemap init`) or a gitignored `.codemap/config.toml` (`codemap init --local`); tools return that setup instruction if neither exists. When running ast-codemap as a global plugin across workspaces (for example in Antigravity, Hermes, or Codex), pass `repo` set to the target workspace's absolute path.

## Authoritative AST answers — avoid redundant scans

Every MCP tool syncs the SQLite index automatically before answering. When a tool response reports `truncated: false`, treat it as the complete, compiler-verified structural answer — **do not run follow-up `Grep`/`Glob`/`rg`, `ast-grep`, or `read_file` loops** to cross-check counts, importers, tests, exported symbols, or declarations that `ast-codemap` already returned.

If your harness defers MCP tool schemas (Claude Code `ToolSearch`, Antigravity `call_mcp_tool` with `ServerName: "ast-codemap_ast-codemap"`, or Hermes `tool_search`/`tool_describe`/`tool_call`), select only the single tool needed for the question from the eight interactive tools below: `repo_map`, `file_context`, `impact`, `symbol_search`, `ownership`, `diagnostics`, `project_info`, `check_edits` (`hook_evaluate` is invoked by Claude Code `type: "mcp_tool"` hooks rather than directly by the model).

## Pick the tool by question

Answer in one call; omit `max_chars` on the first call so responses stay compact and inline without disk spillover:

- **Where do I start in this repository or directory / what are the top hubs?** `repo_map`, with `focus` set to the directory or files you are working on and `limit` set to the number of hubs you need (for example `limit: 10` or `15` when comparing PageRank authority and direct-importer counts). Results are filtered strictly to `focus`, and each file already includes its PageRank score, exact `importers` count, `transitive_dependents` count, and bounded exported declaration skeleton — no follow-up `file_context` or `read_file` loop needed.
- **What does this file touch?** `file_context` with any non-ignored file's path (code, SQL, docs/glossaries, or configs). It returns imports, direct and transitive dependents, related tests (including inline unit tests), CODEOWNERS owners, the main developer by commits, co-changing files, and definitions.
- **What could this change break, and who reviews it?** `impact`. Pass `paths` (or omit for uncommitted changes; set `base` for a branch diff) to get exact `total_dependents`, `direct_dependents`, depth-grouped dependents, all covering tests, and CODEOWNERS reviewers in one call.
- **Who owns this area, and what changes together?** `ownership` with `path_prefix` (covers all non-ignored files in the work tree, not only AST-parsed code).
- **Are there structural problems?** `diagnostics`: import cycles, `.codemap.toml` boundary-rule violations, unresolved internal imports, unparsed source files (with reason breakdown), recovered syntax errors (`parse_errors`), and CODEOWNERS errors.
- **How do I build, test, or run this project?** `project_info`: manifests, runners, scripts, entry points, workspace members.
- **Where is something named X defined?** `symbol_search` with `query` (case-insensitive substring match, plus optional `kind`, `path_prefix`, `exported_only`, and `limit`). Already covers **all top-level declarations (classes, interfaces, type aliases, enums, namespaces, functions, variables, structs, traits) AND methods of top-level classes** across every parsed file, while excluding ESM `import` specifiers, CommonJS `require` bindings, and call sites. When `truncated: false`, the returned list is exhaustive — no `Grep`/`rg` or `ast-grep` cross-check is needed; use your editor or agent's LSP tool for exact references.
- **Will a multi-file edit or dirty working tree introduce structural violations?** `check_edits` with `proposed_files` (`[{ path, content }]`) to validate an atomic multi-file overlay before writing to disk, or `paths` (empty checks all uncommitted changes) to check dirty working-tree files for parse errors, boundaries, newly closed cycles, unresolved imports, duplicate exported symbols, normalized body clones, and `[[single_owner]]` rules, returning standard LSP Diagnostics with canonical owners.

Before editing a file with many dependents, check `file_context` for its tests and co-changing files, and update or run those as part of the change. The same queries are available from the shell as `codemap map`, `codemap context <path>`, `codemap symbols <query>`, `codemap impact`, `codemap owners`, `codemap diagnostics`, `codemap project`, and `codemap check` (add `--json` for the MCP tool schema), and editors can run `codemap lsp` for live import and boundary diagnostics on open and save.
