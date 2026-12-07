---
name: codemap
description: Use the codemap MCP tools or CLI to learn a repository's structure and change risk before exploring or editing it - which files matter most, what imports a file, what a change affects, its tests, owners, files that usually change with it, import cycles and boundary violations, and project scripts. Use LSP tools instead for a symbol's definition, references, call hierarchy, types, and type errors.
---

# codemap

codemap keeps a local SQLite index of a git work tree — AST symbols, skeletons, and imports for TypeScript, JavaScript, Rust, Python, Go, and SQL, plus metadata, CODEOWNERS, and commit history for every non-ignored file (including docs, glossaries, schemas, and configs) — in the work tree's `.codemap/` directory. It activates in repositories that have a `.codemap.toml` at the root (`codemap init`) or a gitignored `.codemap/config.toml` (`codemap init --local`); tools return that setup instruction if neither exists. When running codemap as a global plugin across workspaces (for example in Antigravity, Hermes, or Codex), pass `repo` set to the target workspace's absolute path.

Pick the tool by question:

- **Where do I start in this repository or directory?** `repo_map`, with `focus` set to the directory or files you are working on. It returns entry points and files ranked by weighted importance in the import graph, each with its declarations.
- **What does this file touch?** `file_context` with any non-ignored file's path (code, SQL, docs/glossaries, or configs). It returns imports, files that import it (direct and transitive), related tests (including inline unit tests), CODEOWNERS owners, the main developer by commits, and files that change in the same commits.
- **What could this change break, and who reviews it?** `impact`. With no paths it uses the uncommitted changes; set `base` (for example `main`) to include the whole branch.
- **Who owns this area, and what changes together?** `ownership` with `path_prefix` (covers all non-ignored files in the work tree, not only AST-parsed code).
- **Are there structural problems?** `diagnostics`: import cycles, `.codemap.toml` boundary-rule violations, unresolved internal imports, unparsed source files, and CODEOWNERS errors.
- **How do I build, test, or run this project?** `project_info`: manifests, runners, scripts, entry points, workspace members.
- **Where is something named X defined?** `symbol_search` with part of the name, then your editor or agent's LSP tool for exact references.

Before editing a file with many dependents, check `file_context` for its tests and co-changing files, and update or run those as part of the change. The same queries are available from the shell as `codemap map`, `codemap context <path>`, `codemap symbols <query>`, `codemap impact`, `codemap owners`, `codemap diagnostics`, and `codemap project` (add `--json` for the MCP tool schema).
