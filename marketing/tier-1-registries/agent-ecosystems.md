# Tier 1: Agent-Specific Plugin, Skill & Community Submissions

Copy-paste PR entries, Discord `#showcase` posts, and editor recipes tailored to each coding agent ecosystem supported natively by `ast-codemap`.

---

## 1. Claude Code (`hesreallyhim/awesome-claude-code` & Claude Developers Discord)

### PR for `hesreallyhim/awesome-claude-code`

- **Target Section:** Plugins / MCP Servers / Hooks (alphabetical)
- **PR Title:** `Add ast-codemap — local Rust AST repo map plugin, MCP server & lifecycle hooks`
- **Exact Entry:**

```markdown
- [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) - Native Claude Code marketplace plugin (`claude plugin marketplace add jmclaughlin724/ast-codemap`) shipping 7 read-only MCP tools and automatic lifecycle hooks (`SessionStart`, `PreToolUse`, `PostToolUse`) backed by a local Rust + SQLite AST/git graph. Cuts Claude Code turns and tokens on `grafana/grafana` ([benchmarks](https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks)).
```

### Claude Developers Discord `#showcase` Post

````markdown
Built **ast-codemap** (`v0.5.4`) — a local Rust + SQLite plugin for Claude Code (7 read-only MCP tools + automatic `SessionStart` / `PreToolUse` / `PostToolUse` lifecycle hooks) so Claude stops burning turns grepping blind across `index.ts` barrels and workspace packages.

**Headless A/B benchmark on `grafana/grafana` (Claude Code):**

- Turns and tool calls: **far fewer**
- Total tokens: **lower**
- Wall time: **shorter**
- Accuracy: graded against the TypeScript compiler's import graph on `FolderPath.tsx`, codemap finds far more dependents and covering tests than `Grep` ([accuracy table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#itemized-5-task-accuracy-and-noise-breakdown))
- Every figure: https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks

**Install once at user scope (silent in uninitialized repos):**

```bash
claude plugin marketplace add jmclaughlin724/ast-codemap
claude plugin install --scope user ast-codemap@ast-codemap
```

Then run `codemap init --local` (zero repo footprint) or `codemap init` (team `.codemap.toml`) inside any TS/JS, Rust, Python, or Go repo. No Rust toolchain required — the plugin launcher auto-downloads and SHA-256-verifies the prebuilt binary.

Repo: https://github.com/jmclaughlin724/ast-codemap
Benchmarks & docs: https://jmclaughlin724.github.io/ast-codemap/benchmarks
````

---

## 2. Nous Hermes Agent (Nous Research Discord `#hermes` / `#showcase`)

> **Why this converts well:** `ast-codemap` ships a native unified Hermes v2 plugin (`hermes/ast-codemap/` with `plugin.yaml`, `__init__.py`, `desktop/plugin.js`, and `skills/ast-codemap/SKILL.md` — 8 native tools, 7 hooks, 2 middleware stages, and a Desktop pane/chip) and cut Hermes tokens and wall-clock time across all three benchmark tasks on `grafana/grafana` ([agent table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks)).

````markdown
Shipped **ast-codemap v0.5.4** as a native unified **Hermes v2** plugin for **Nous Hermes Agent** (`hermes/ast-codemap/`).

It gives Hermes a fully local Rust + SQLite AST import graph, PageRank architecture hubs, transitive blast radius, covering tests, `CODEOWNERS`, and rename-aware git co-change coupling across TypeScript, JavaScript, Rust, Python, and Go (plus `.sql` and other tracked files via `sqlx::query_file*!`, `include_str!`, `//go:embed`, and git co-change history) — zero cloud calls, zero daemon.

**Headless Hermes A/B results on `grafana/grafana`:**

- Total tokens: **far fewer**
- Fresh + output tokens: **far fewer**
- Wall time: **shorter** (with its largest blast-radius reduction on `FolderPath.tsx`)
- Every figure, with the Hermes version and model: https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks

**Install:**

```bash
hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap
hermes plugins enable ast-codemap
```

Repo: https://github.com/jmclaughlin724/ast-codemap
Full benchmark methodology & scripts: https://jmclaughlin724.github.io/ast-codemap/benchmarks
````

---

## 3. OpenAI Codex Community / Forum Showcase

````markdown
**ast-codemap v0.5.4 — Local Rust AST blast-radius, covering tests & git co-change plugin for OpenAI Codex**

When Codex researches a large monorepo with read-only shell grep loops, indirect imports behind `index.ts` barrels and workspace packages force multi-turn scans that still miss most callers.

`ast-codemap` parses TS/JS, Rust, Python, and Go plus git history for every tracked file into a local SQLite WAL index (`index-v10.sqlite3`, fast incremental resync) and ships an **Agent Plugins v1.0.0** `codex/ast-codemap/plugin.json` (`extensions["com.openai"]`) + `.agents/plugins/marketplace.json` bundle plus a generated `--agent codex` hook wire contract (with Unix `command` and Windows `commandWindows`).

**Why it fits `codex exec` on large TypeScript and polyglot monorepos (`grafana/grafana`, `microsoft/vscode`):**

- Blast Radius (`FolderPath.tsx`): **exact transitive dependents and covering Jest suites** in one call instead of multi-turn shell grep loops
- Wire-size bonus: we tuned `codemap mcp` specifically after noticing Codex serializes both `content` and `structuredContent`, shrinking `repo_map` RPC payloads.
- Reproducible benchmark harness (includes `--only codex`): https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks

**Install:**

```bash
codex plugin marketplace add jmclaughlin724/ast-codemap
codex plugin add ast-codemap@ast-codemap
```

Repo & docs: https://github.com/jmclaughlin724/ast-codemap · https://jmclaughlin724.github.io/ast-codemap/integrations
````

---

## 4. Google Antigravity Community Showcase

````markdown
**ast-codemap v0.5.4 — Native Antigravity plugin for local AST blast radius, PageRank hubs & git co-changes**

`ast-codemap` ships an isolated `antigravity/ast-codemap/` bundle (`plugin.json`, `mcp_config.json`, `hooks.json`, `rules/AGENTS.md`, and `skills/ast-codemap/SKILL.md`, passing `agy plugin validate --strict`), 7 read-only MCP tools, `SessionStart` / `PostToolUse` / `PostInvocation` lifecycle hooks, and the `/ast-codemap` skill backed by a single local Rust + SQLite binary (`0` cloud bytes).

**Headless `agy` A/B results on `grafana/grafana`:**

- Blast Radius (`FolderPath.tsx`): **far fewer tokens**, **faster**, and no disk spillovers
- 3-task aggregate: **fewer tokens**, **faster**, and higher oracle recall
- Every figure, with the `agy` version and model: https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks

**Install:**

```bash
git clone --depth 1 https://github.com/jmclaughlin724/ast-codemap.git ~/.local/share/ast-codemap
agy plugin validate ~/.local/share/ast-codemap/antigravity/ast-codemap --strict
agy plugin install ~/.local/share/ast-codemap/antigravity/ast-codemap
```

Docs & reproducible benchmarks: https://jmclaughlin724.github.io/ast-codemap/benchmarks
````

---

## 5. Cursor, Windsurf, Cline & Zed Community Forum Recipes

### Title

`Give Cursor / Zed a local AST blast-radius, covering-test, and git co-change graph (single Rust binary, 0 cloud bytes)`

### Body

````markdown
If you work in a medium-to-large TypeScript, Rust, Python, or Go repo, you've probably seen your agent grep for a filename, miss everything imported through `index.ts` barrels or workspace packages, and skip half the relevant tests.

I built **ast-codemap** (`MIT`, pure Rust + local SQLite WAL, fast incremental sync) to give any MCP editor structural answers in one tool call:

1. **Install the binary (no Rust toolchain needed):**

   ```bash
   brew install jmclaughlin724/tap/ast-codemap
   # or standalone installer:
   # curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.sh | sh
   ```

2. **Initialize your repo locally (gitignored, zero repo footprint):**

   ```bash
   codemap init --local && codemap index --full
   ```

3. **Add `ast-codemap` as a stdio MCP server:**

   **Cursor (`.cursor/mcp.json` or `~/.cursor/mcp.json`) / Windsurf / Cline:**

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

   **Zed (`~/.config/zed/settings.json`):**

   ```json
   {
     "context_servers": {
       "ast-codemap": {
         "command": {
           "path": "codemap",
           "args": ["mcp"]
         }
       }
     }
   }
   ```

What it adds alongside your editor's LSP (plus optional `codemap lsp` for live import & boundary diagnostics):

- `repo_map` — PageRank-ranked architecture hubs with compact public signatures (a small fraction of the tokens of reading a package)
- `impact` — Direct + transitive blast radius, covering tests, and `CODEOWNERS` reviewers
- `file_context` — Imports, dependents, tests, and rename-aware git co-change files (catches `.sql` migrations, `.proto`, and config pairs that never share code identifiers)
- `diagnostics` — Load-time import cycles (ignores `import type`) and `.codemap.toml` `[[boundaries]]` checks

Repo & reproducible `grafana/grafana` + `microsoft/vscode` benchmarks: https://github.com/jmclaughlin724/ast-codemap
````
