---
name: codemap
description: Use the codemap MCP tools to learn a repository's structure and change risk before exploring or editing it - which files matter most, what imports a file, what a change affects, its tests, owners, files that usually change with it, import cycles and boundary violations, and project scripts. Use the LSP tool instead for a symbol's definition, references, call hierarchy, types, and type errors.
---

# codemap

codemap keeps an index of the current git work tree (TypeScript, JavaScript, Rust, Python, Go) and its commit history in the work tree's `.codemap/` directory. It works only in repositories that have a `.codemap.toml` at the root; `codemap init` writes one with every setting at its recommended value, and the tools answer with that instruction where it is missing. The session-start context already gives the branch, uncommitted files, manifests, the most depended-on files, and diagnostic counts.

Pick the tool by question:

- **Where do I start in this repository or directory?** `repo_map`, with `focus` set to the directory or files you are working on. It returns files ranked by importance in the import graph, each with its declarations.
- **What does this file touch?** `file_context` with the file's path. It returns imports, files that import it (direct and transitive), related tests, CODEOWNERS owners, the main developer by commits, and files that change in the same commits.
- **What could this change break, and who reviews it?** `impact`. With no paths it uses the uncommitted changes; set `base` (for example `main`) to include the whole branch.
- **Who owns this area, and what changes together?** `ownership` with `path_prefix`.
- **Are there structural problems?** `diagnostics`: import cycles, `.codemap.toml` boundary-rule violations, relative imports that do not resolve, CODEOWNERS errors.
- **How do I build, test, or run this project?** `project_info`: manifests, runners, scripts, entry points, workspace members.
- **Where is something named X defined?** `symbol_search` with part of the name, then the LSP tool for its references.

Before editing a file with many dependents, check `file_context` for its tests and co-changing files, and update or run those as part of the change. The same queries are available from the shell as `codemap map`, `codemap context <path>`, `codemap symbols <query>`, `codemap impact`, `codemap owners`, `codemap diagnostics`, and `codemap project` (add `--json` for the tool's schema).
