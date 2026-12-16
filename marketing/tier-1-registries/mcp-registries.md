# Tier 1: MCP Registries, Directories & Awesome-MCP Submissions

Use this sheet to list `ast-codemap` across every major MCP discovery channel **before** public launch day.

---

## 1. Official Model Context Protocol Registry (`registry.modelcontextprotocol.io`)

The repository root already includes [`server.json`](../../server.json) (`io.github.jmclaughlin724/ast-codemap`, declaring the crates.io `cargo` package `ast-codemap` with `packageArguments: ["mcp"]` and synced automatically by `npm run release:prepare`) alongside the visible `mcp-name: io.github.jmclaughlin724/ast-codemap` ownership token in [`README.md`](../../README.md) required by upstream `ValidateCargo` once the matching crate version is live on crates.io.

```bash
# Install mcp-publisher (macOS / Linux via Homebrew or Go)
brew install mcp-publisher
# Or: go install github.com/modelcontextprotocol/registry/cmd/mcp-publisher@latest

# Validate server.json against https://registry.modelcontextprotocol.io/v0/validate
mcp-publisher validate

# Authenticate via GitHub OAuth (verifies io.github.jmclaughlin724 namespace ownership)
mcp-publisher login github

# Publish server.json once the matching ast-codemap version is live on crates.io
mcp-publisher publish
```

Verify the live entry at:
`https://registry.modelcontextprotocol.io/v0/servers?search=jmclaughlin724/ast-codemap`

---

## 2. Web MCP Directories (Copy-Paste Form Payloads)

### Shared Metadata Fields

Use these exact values across **Smithery.ai**, **Glama.ai**, **PulseMCP**, **mcp.so**, and **Cursor Directory**:

- **Server Name:** `ast-codemap`
- **Repository URL:** `https://github.com/jmclaughlin724/ast-codemap`
- **Homepage / Docs URL:** `https://jmclaughlin724.github.io/ast-codemap`
- **License:** `MIT`
- **Transport:** `stdio` (fully local, zero network calls, zero telemetry)
- **One-Line Tagline (99 chars):**
  > Local Rust AST import graph, blast radius, tests, CODEOWNERS & git co-changes for AI coding agents.
- **Short Description (~70 words):**
  > `ast-codemap` replaces blind `Glob`/`Grep` exploration with a single local Rust + SQLite binary (`codemap`). It parses TypeScript, JavaScript, Rust, Python, and Go — plus `CODEOWNERS` and rename-aware `.git` co-change history for every tracked file — into a local WAL index (`index-v10.sqlite3`) that an incremental `stat` sync keeps fresh. Exposes 9 read-only MCP tools (`repo_map`, `file_context`, `impact`, `symbol_search`, `ownership`, `diagnostics`, `project_info`, `check_edits`, `hook_evaluate`), a diagnostics LSP (`codemap lsp`), and native plugins for Claude Code, OpenAI Codex, Google Antigravity (with fail-closed lifecycle hooks), and Nous Hermes Agent (MCP + skill).
- **Categories / Tags:** `developer-tools`, `code-analysis`, `ast`, `git`, `monorepo`, `refactoring`, `rust`, `sqlite`, `local-first`
- **Logo / Icon URL:** `https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/v0.5.4/assets/icon.png`
- **Social Preview URL:** `https://jmclaughlin724.github.io/ast-codemap/og/social-card.png`
- **Install & Run Config (stdio):**

```json
{
  "mcpServers": {
    "ast-codemap": {
      "command": "codemap",
      "args": ["mcp"]
    }
  }
}
```

- **Install Binary Prerequisites:**
  ```bash
  brew install jmclaughlin724/tap/ast-codemap
  # or standalone installer: curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.sh | sh
  # or: cargo install ast-codemap
  ```

### Directory-Specific Notes

1. **Glama.ai (`https://glama.ai/mcp/servers`):**
   - Root [`glama.json`](../../glama.json) is already committed with `"maintainers": ["jmclaughlin724"]` so ownership verification passes automatically when you submit `https://github.com/jmclaughlin724/ast-codemap`.
2. **Smithery.ai (`https://smithery.ai/new`):**
   - Connect GitHub repo `jmclaughlin724/ast-codemap`, mark as **Local stdio** server (`codemap mcp`), and list the 7 read-only tools:
     - `repo_map` — PageRank-ranked repository/folder architecture map with declaration skeletons
     - `file_context` — Direct/transitive dependents, imports, covering tests, `CODEOWNERS`, and git co-changes
     - `impact` — Branch/uncommitted blast radius, depth-grouped dependents, tests, and reviewers
     - `symbol_search` — Pure AST declaration search (excludes ESM `import` and CommonJS `require` bindings)
     - `ownership` — `CODEOWNERS`, top git authors, and rename-aware co-change coupling across all tracked files
     - `diagnostics` — Load-time import cycles (ignores `import type`), `.codemap.toml` boundary violations, unresolved imports
     - `project_info` — Workspace manifests, package runners, scripts, and entry points
3. **PulseMCP (`https://www.pulsemcp.com/submit`):**
   - Submit `https://github.com/jmclaughlin724/ast-codemap` with the short description above.
   - **Editorial Note for PulseMCP Weekly Newsletter:**
     > Worth flagging for the weekly newsletter: `ast-codemap` v0.5.4 includes reproducible headless A/B MCP benchmarks across Claude Code, Google Antigravity, and Nous Hermes Agent on `grafana/grafana` (plus scaling measurements through `microsoft/vscode`), where every harness used fewer total session tokens and less wall time, and documents real MCP wire-size and isolation lessons (including eliminating Antigravity disk spillovers, isolating Hermes profiles, and avoiding eager ToolSearch bloat). Live benchmark tables: https://jmclaughlin724.github.io/ast-codemap/benchmarks
4. **mcp.so (`https://mcp.so/submit`)** & **Cursor Directory (`https://cursor.directory/mcp`):**
   - Submit using the shared fields and `mcpServers` JSON above; highlight zero cloud bytes and TypeScript/JS/Rust/Python/Go monorepo support.

---

## 3. GitHub Awesome-MCP PR Entries (Ready to Paste)

### A. `punkpeye/awesome-mcp-servers`

- **Target File:** `README.md`
- **Target Section:** `### 💻 Coding Agents` (or `### 🛠️ Developer Tools`) — place alphabetically under `jmclaughlin724/ast-codemap`
- **PR Title:** `Add ast-codemap (local Rust AST, blast radius & git co-change MCP server)`
- **Exact Bullet Line:**

```markdown
- [jmclaughlin724/ast-codemap](https://github.com/jmclaughlin724/ast-codemap) 🦀 🏠 🍎 🐧 🪟 - Local Rust + SQLite AST import graph, PageRank architecture maps, blast radius, covering tests, `CODEOWNERS`, and rename-aware git co-change coupling for TS/JS, Rust, Python, and Go (plus `.sql`/config embed & co-change tracking).
```

### B. `wong2/awesome-mcp-servers`

- **Target File:** `README.md`
- **Target Section:** `## Developer Tools` (alphabetical)
- **PR Title:** `Add ast-codemap MCP server`
- **Exact Bullet Line:**

```markdown
- [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) - Single local Rust binary exposing 7 read-only MCP tools for AST import graphs, PageRank hubs, transitive blast radius, covering tests, `CODEOWNERS`, architectural boundary diagnostics, and git co-change coupling across TS/JS, Rust, Python, and Go (plus tracked `.sql` embeds & co-changes).
```

### C. `appcypher/awesome-mcp-servers`

- **Target File:** `README.md`
- **Target Section:** `### Developer Tools` (alphabetical)
- **PR Title:** `Add ast-codemap — local Rust AST repo map & impact analysis MCP server`
- **Exact Bullet Line:**

```markdown
- [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) - Local Rust + SQLite AST repository map and impact-analysis MCP server (`repo_map`, `file_context`, `impact`, `symbol_search`, `ownership`, `diagnostics`, `project_info`) with native plugins for Claude Code, Codex, Antigravity (with lifecycle hooks), and Hermes (MCP + skill).
```

### D. `modelcontextprotocol/servers` (Community Servers)

- **Target File:** `README.md` (Community Servers section, alphabetical)
- **PR Title:** `Add ast-codemap community server`
- **Exact Bullet Line:**

```markdown
- **[ast-codemap](https://github.com/jmclaughlin724/ast-codemap)** - Local Rust AST import graph, blast radius, covering test discovery, `CODEOWNERS`, architectural boundary diagnostics, and git co-change coupling for TypeScript, JavaScript, Rust, Python, and Go repositories (plus `.sql`/config co-changes & embeds).
```
