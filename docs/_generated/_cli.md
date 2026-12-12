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
- [`codemap mcp`↴](#codemap-mcp)
- [`codemap lsp`↴](#codemap-lsp)
- [`codemap hook`↴](#codemap-hook)

## `codemap`

Repository code map: import graph, ranked skeletons, impact, ownership, co-change, project commands

**Usage:** `codemap [OPTIONS] <COMMAND>`

### **Subcommands:**

- `init` — Write `.codemap.toml` with every setting at its recommended value
- `index` — Bring the index and commit history up to date
- `map` — Files ranked by importance with their declaration skeletons
- `context` — One file's imports, dependents, tests, owners, co-changes, and definitions
- `symbols` — Definitions whose name contains QUERY
- `impact` — Files affected by a change, their tests, and reviewers (default: uncommitted changes)
- `owners` — Hotspots, CODEOWNERS and commit ownership, and logically coupled files
- `diagnostics` — Import cycles, boundary violations, unresolved imports, CODEOWNERS errors
- `project` — Branch, changed files, languages, and manifests with scripts and entry points
- `mcp` — Serve the MCP tools over stdio
- `lsp` — Serve a file's import problems to editors as Language Server Protocol diagnostics over stdio
- `hook` — Handle an agent lifecycle hook event read from stdin

### **Options:**

- `--root <PATH>` — Any path inside the git work tree to use (default: the current directory)
- `--json` — Print JSON (the same schema as the MCP tools) instead of text

## `codemap init`

Write `.codemap.toml` with every setting at its recommended value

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

- `<PATHS>`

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
  - `pre-edit`:
    PreToolUse (Write, Edit, NotebookEdit, apply_patch): once per file per session, note dependents, tests, owners, co-changes
  - `post-edit`:
    PostToolUse (Write, Edit, NotebookEdit, apply_patch, edit_file, write_file): re-index the file and report problems the edit introduced. After a tool that names no file (Bash, PowerShell, Monitor, run_command, an MCP tool): re-sync the index
  - `post-invocation`:
    PostInvocation (Antigravity): inject queued post-edit diagnostics as a system message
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
    Google Antigravity command hook JSON wire format (`session-start`, `post-edit`, and `post-invocation`)
