# Tier 1: MCP Registries, Directories & Awesome-MCP Submissions

Use this sheet to list `ast-codemap` across every major MCP discovery channel **before** public launch day.

---

## 1. Official Model Context Protocol Registry (`registry.modelcontextprotocol.io`)

The repository root already includes [`server.json`](../../server.json) (`io.github.jmclaughlin724/ast-codemap`, synced automatically by `npm run release:prepare`).

```bash
# Install mcp-publisher (macOS / Linux via Homebrew or Go)
brew install mcp-publisher
# Or: go install github.com/modelcontextprotocol/registry/cmd/mcp-publisher@latest

# Authenticate via GitHub OAuth (verifies io.github.jmclaughlin724 namespace ownership)
mcp-publisher login github

# Validate and publish server.json from the repo root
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
- **Transport:** `stdio` (100% local, zero network calls, zero telemetry)
- **One-Line Tagline (95 chars):**
  > Local Rust AST import graph, blast radius, tests, CODEOWNERS & git co-changes for AI coding agents.
- **Short Description (~80 words):**
  > `ast-codemap` replaces blind `Glob`/`Grep` exploration with a single local Rust + SQLite v3 binary (`codemap`). It parses TypeScript, JavaScript, Rust, Python, Go, and SQL — plus `CODEOWNERS` and rename-aware `.git` co-change history — into a local index that stays fresh in milliseconds (~36 ms stat sync across 4,584 files in `facebook/react`). Exposes 7 read-only MCP tools (`repo_map`, `file_context`, `impact`, `symbol_search`, `ownership`, `diagnostics`, `project_info`) alongside native lifecycle hooks for Claude Code, OpenAI Codex, Google Antigravity, and Nous Hermes Agent.
- **Categories / Tags:** `developer-tools`, `code-analysis`, `ast`, `git`, `monorepo`, `refactoring`, `rust`, `sqlite`, `local-first`
- **Logo / Icon URL:** `https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/assets/icon.png`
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
     - `impact` — Exact branch/uncommitted blast radius, depth-grouped dependents, tests, and reviewers
     - `symbol_search` — Pure AST declaration search (excludes ESM `import` and CommonJS `require` bindings)
     - `ownership` — `CODEOWNERS`, top git authors, and rename-aware co-change coupling across all tracked files
     - `diagnostics` — Load-time import cycles (ignores `import type`), `.codemap.toml` boundary violations, unresolved imports
     - `project_info` — Workspace manifests, package runners, scripts, and entry points
3. **PulseMCP (`https://www.pulsemcp.com/submit`):**
   - Submit `https://github.com/jmclaughlin724/ast-codemap` with the short description above.
   - **Editorial Note for PulseMCP Weekly Newsletter:**
     > Worth flagging for the weekly newsletter: `ast-codemap` v0.3.1 includes reproducible headless A/B MCP benchmarks across 4 agent harnesses (Claude Code, OpenAI Codex, Google Antigravity, and Nous Hermes Agent) on `facebook/react` (4,584 files), cutting total session tokens 42.5%–65.4% and documenting real MCP wire-size lessons (including eliminating Antigravity disk spillovers and Codex dual-serializing `content` + `structuredContent`). Live benchmark tables: https://jmclaughlin724.github.io/ast-codemap/benchmarks
4. **mcp.so (`https://mcp.so/submit`)** & **Cursor Directory (`https://cursor.directory/mcp`):**
   - Submit using the shared fields and `mcpServers` JSON above; highlight zero cloud bytes and TypeScript/JS/Rust/Python/Go/SQL monorepo support.

---

## 3. GitHub Awesome-MCP PR Entries (Ready to Paste)

### A. `punkpeye/awesome-mcp-servers`

- **Target File:** `README.md`
- **Target Section:** `### 💻 Coding Agents` (or `### 🛠️ Developer Tools`) — place alphabetically under `jmclaughlin724/ast-codemap`
- **PR Title:** `Add ast-codemap (local Rust AST, blast radius & git co-change MCP server)`
- **Exact Bullet Line:**

```markdown
- [jmclaughlin724/ast-codemap](https://github.com/jmclaughlin724/ast-codemap) 🦀 🏠 🍎 🐧 🪟 - Local Rust + SQLite AST import graph, PageRank architecture maps, exact blast radius, covering tests, `CODEOWNERS`, and rename-aware git co-change coupling for TS/JS, Rust, Python, Go, and SQL.
```

### B. `wong2/awesome-mcp-servers`

- **Target File:** `README.md`
- **Target Section:** `## Developer Tools` (alphabetical)
- **PR Title:** `Add ast-codemap MCP server`
- **Exact Bullet Line:**

```markdown
- [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) - Single local Rust binary exposing 7 read-only MCP tools for AST import graphs, PageRank hubs, transitive blast radius, covering tests, `CODEOWNERS`, architectural boundary diagnostics, and git co-change coupling across TS/JS, Rust, Python, Go, and SQL.
```

### C. `appcypher/awesome-mcp-servers`

- **Target File:** `README.md`
- **Target Section:** `### Developer Tools` (alphabetical)
- **PR Title:** `Add ast-codemap — local Rust AST repo map & impact analysis MCP server`
- **Exact Bullet Line:**

```markdown
- [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) - Local Rust + SQLite v3 AST repository map and impact-analysis MCP server (`repo_map`, `file_context`, `impact`, `symbol_search`, `ownership`, `diagnostics`, `project_info`) with native plugins/hooks for Claude Code, Codex, Antigravity, and Hermes.
```

### D. `modelcontextprotocol/servers` (Community Servers)

- **Target File:** `README.md` (Community Servers section, alphabetical)
- **PR Title:** `Add ast-codemap community server`
- **Exact Bullet Line:**

```markdown
- **[ast-codemap](https://github.com/jmclaughlin724/ast-codemap)** - Local Rust AST import graph, blast radius, covering test discovery, `CODEOWNERS`, architectural boundary diagnostics, and git co-change coupling for TypeScript, JavaScript, Rust, Python, Go, and SQL repositories.
```
