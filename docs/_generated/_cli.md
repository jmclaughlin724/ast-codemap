This document contains the help content for the `codemap` command-line program.

**Command Overview:**

- [`codemap`↴](#codemap)
- [`codemap init`↴](#codemap-init)
- [`codemap index`↴](#codemap-index)
- [`codemap map`↴](#codemap-map)
- [`codemap context`↴](#codemap-context)
- [`codemap symbols`↴](#codemap-symbols)
- [`codemap impact`↴](#codemap-impact)
- [`codemap owners`↴](#codemap-owners)
- [`codemap diagnostics`↴](#codemap-diagnostics)
- [`codemap project`↴](#codemap-project)
- [`codemap check`↴](#codemap-check)
- [`codemap mcp`↴](#codemap-mcp)
- [`codemap lsp`↴](#codemap-lsp)
- [`codemap hook`↴](#codemap-hook)

## `codemap`

Repository code map: import graph, ranked skeletons, impact, ownership, co-change, project commands

**Usage:** `codemap [OPTIONS] <COMMAND>`

### **Subcommands:**

- `init` — Create shared repository policy in `.codemap.toml` or use --local for private exploration
- `index` — Bring the index and commit history up to date
- `map` — Files ranked by importance with their declaration skeletons
- `context` — One file's imports, dependents, tests, owners, co-changes, and definitions
- `symbols` — Definitions whose name contains QUERY
- `impact` — Files affected by a change, their tests, and reviewers (default: uncommitted changes)
- `owners` — Hotspots, CODEOWNERS and commit ownership, and logically coupled files
- `diagnostics` — Import cycles, boundary violations, unresolved imports, CODEOWNERS errors
- `project` — Branch, changed files, languages, and manifests with scripts and entry points
- `check` — Validate proposed edits or working-tree changes for structural, parse, cycle, boundary, duplicate, single-owner, re-export, glob-import, and indirect-import violations, plus pass-through wrappers in JS/TS files (emits LSP Diagnostics with --json)
- `mcp` — Serve the MCP tools over stdio
- `lsp` — Serve a file's import problems to editors as Language Server Protocol diagnostics over stdio
- `hook` — Handle an agent lifecycle hook event read from stdin

### **Options:**

- `--root <PATH>` — Any path inside the configured work tree to use (default: the current directory)
- `--json` — Print JSON (the same schema as the MCP tools) instead of text
- `--cursor <CURSOR>` — Continue a map, context, symbols, impact, owners, diagnostics or project query using its next_cursor

## `codemap init`

Create shared repository policy in `.codemap.toml` or use --local for private exploration

**Usage:** `codemap init [OPTIONS]`

### **Options:**

- `--local` — Write `.codemap/config.toml` (gitignored) instead of `.codemap.toml`

## `codemap index`

Bring the index and commit history up to date

**Usage:** `codemap index [OPTIONS]`

### **Options:**

- `--full` — Drop the index and rebuild it

## `codemap map`

Files ranked by importance with their declaration skeletons

**Usage:** `codemap map [OPTIONS]`

### **Options:**

- `--focus <PATH>` — Center the ranking on these files or directories (filters returned files to focus)
- `--limit <N>` — Maximum number of ranked files to return
- `--max-chars <N>`

## `codemap context`

One file's imports, dependents, tests, owners, co-changes, and definitions

**Usage:** `codemap context [OPTIONS] <PATH>`

### **Arguments:**

- `<PATH>`

### **Options:**

- `--max-chars <N>`

## `codemap symbols`

Definitions whose name contains QUERY

**Usage:** `codemap symbols [OPTIONS] <QUERY>`

### **Arguments:**

- `<QUERY>`

### **Options:**

- `--kind <KIND>` — Only definitions of this kind

  Possible values: `class`, `function`, `method`, `interface`, `type`, `enum`, `namespace`, `variable`, `struct`, `union`, `trait`, `module`, `macro`, `constant`

- `--path-prefix <PATH>` — Only definitions in files under this directory (relative to the repository root)
- `--exported-only` — Only exported / public definitions
- `--limit <LIMIT>`
- `--max-chars <N>`

## `codemap impact`

Files affected by a change, their tests, and reviewers (default: uncommitted changes)

**Usage:** `codemap impact [OPTIONS] [PATHS]...`

### **Arguments:**

- `<PATHS>` — Files or directories to inspect. Directories select indexed descendants; skipped paths make impact incomplete.

### **Options:**

- `--base <REV>` — Also include changes since the merge base with this revision
- `--max-chars <N>`

## `codemap owners`

Hotspots, CODEOWNERS and commit ownership, and logically coupled files

**Usage:** `codemap owners [OPTIONS] [PATH_PREFIX]`

### **Arguments:**

- `<PATH_PREFIX>`

### **Options:**

- `--max-chars <N>`

## `codemap diagnostics`

Import cycles, boundary violations, unresolved imports, CODEOWNERS errors

**Usage:** `codemap diagnostics [OPTIONS] [PATH_PREFIX]`

### **Arguments:**

- `<PATH_PREFIX>`

### **Options:**

- `--max-chars <N>`

## `codemap project`

Branch, changed files, languages, and manifests with scripts and entry points

**Usage:** `codemap project [OPTIONS]`

### **Options:**

- `--max-chars <N>`

## `codemap check`

Validate proposed edits or working-tree changes for structural, parse, cycle, boundary, duplicate, single-owner, re-export, glob-import, and indirect-import violations, plus pass-through wrappers in JS/TS files (emits LSP Diagnostics with --json)

**Usage:** `codemap check [OPTIONS] [PATHS]...`

### **Arguments:**

- `<PATHS>`

### **Options:**

- `--stdin-json` — Read a JSON array of proposals with path and content fields. Use null to delete or an empty string for an empty file
- `--proposals-file <PATH>` — Read a JSON array of proposals with path and content fields from a UTF-8 file instead of stdin
- `--findings-only` — Omit advisory cohesion reviews from the summary output
- `--base <REV>` — Compare the candidate work tree against an immutable git revision instead of only uncommitted changes

## `codemap mcp`

Serve the MCP tools over stdio

**Usage:** `codemap mcp`

## `codemap lsp`

Serve a file's import problems to editors as Language Server Protocol diagnostics over stdio

**Usage:** `codemap lsp`

## `codemap hook`

Handle an agent lifecycle hook event read from stdin

**Usage:** `codemap hook [OPTIONS] <ACTION>`

### **Arguments:**

- `<ACTION>`

  Possible values:
  - `session-start`:
    SessionStart: refresh the index and describe the repository
  - `history`:
    SessionStart (async): bring commit history up to date
  - `user-prompt-submit`:
    UserPromptSubmit: inject canonical owners and blast-radius context for paths and symbols referenced in the prompt
  - `subagent-start`:
    SubagentStart: inject repository map and canonical-owner orientation into subagents before their first prompt
  - `pre-invocation`:
    PreInvocation (Antigravity): refresh stale index on turn start, inject debounced context for referenced paths/symbols or post-compaction state, and drain queued notes
  - `pre-edit`:
    PreToolUse: fail-closed multi-file pre-write validation (config, boundaries, cycles, parse errors, duplicates, single-owner rules, re-exports, glob imports, indirect imports, pass-through wrappers, dynamic shell targets) plus blast-radius/divert context
  - `pre-skill-shell-command`:
    PreSkillShellCommand (Claude Code): fail-closed AST validation of shell commands embedded inside skills and slash commands
  - `post-edit`:
    PostToolUse: re-sync changed files on disk and report newly introduced structural, parse, or duplicate problems
  - `post-tool-use-failure`:
    PostToolUseFailure (Claude Code): re-sync after failed tool calls that may leave partial writes on disk and report introduced problems
  - `post-tool-batch`:
    PostToolBatch (Claude Code): single atomic multi-file sync and verification after a parallel tool batch completes
  - `post-invocation`:
    PostInvocation (Antigravity): inject queued post-edit diagnostics as a system message
  - `pre-compact`:
    PreCompact: clear hook_seen deduplication state before context compaction
  - `post-compact`:
    PostCompact: clear hook_seen deduplication state after context compaction
  - `cwd-changed`:
    CwdChanged (Claude Code): return updated FileChanged watchPaths for the new working directory
  - `directory-added`:
    DirectoryAdded (Claude Code): sync newly added repository directories
  - `file-changed`:
    FileChanged (async): re-sync after HEAD or a watched configuration file changes
  - `session-end`:
    SessionEnd: forget the session's PreToolUse notes

### **Options:**

- `--agent <AGENT>` — Agent harness wire format

  Default value: `claude`

  Possible values:
  - `claude`:
    Claude Code hook JSON wire format (default)
  - `codex`:
    OpenAI Codex CLI hook JSON wire format
  - `antigravity`:
    Google Antigravity command hook JSON wire format (`session-start`, `pre-invocation`, `pre-edit`, `post-edit`, and `post-invocation`)
  - `hermes`:
    Hermes Agent native plugin hook JSON wire format (`session-start`, `user-prompt-submit`, `pre-edit`, `post-edit`, `pre-compact`, `post-compact`, and `session-end`)
