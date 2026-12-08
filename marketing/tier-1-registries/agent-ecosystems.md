# Tier 1: Agent-Specific Plugin, Skill & Community Submissions

Copy-paste PR entries, Discord `#showcase` posts, and editor recipes tailored to each coding agent ecosystem supported natively by `ast-codemap`.

---

## 1. Claude Code (`hesreallyhim/awesome-claude-code` & Claude Developers Discord)

### PR for `hesreallyhim/awesome-claude-code`
- **Target Section:** Plugins / MCP Servers / Hooks (alphabetical)
- **PR Title:** `Add ast-codemap — local Rust AST repo map plugin, MCP server & lifecycle hooks`
- **Exact Entry:**

```markdown
- [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) - Native Claude Code marketplace plugin (`claude plugin marketplace add jmclaughlin724/ast-codemap`) shipping 7 read-only MCP tools and 6 lifecycle hooks (`SessionStart`, `PreToolUse`, `PostToolUse`) backed by a local Rust + SQLite v3 AST/git graph. Cuts Claude Code turns from 27 → 7 (−43.3% tokens, −47% cost, 100% recall) on `facebook/react`.
```

### Claude Developers Discord `#showcase` Post
```markdown
Built **ast-codemap** (`v0.3.1`) — a local Rust + SQLite plugin for Claude Code (7 read-only MCP tools + automatic `SessionStart` / `PreToolUse` / `PostToolUse` lifecycle hooks) so Claude stops burning turns grepping blind across `index.ts` barrels and workspace packages.

**Headless A/B benchmark on `facebook/react` (4,584 files, `claude-opus-5-5`):**
- Turns: `27 → 7` (`24 → 4` tool calls)
- Total tokens: `174.7k → 99.0k` (**−43.3%**) · API cost: `$0.56 → $0.30` (**−47%**)
- Wall time: `104.1s → 40.1s` (**2.6× faster**)
- Ground-truth recall: `54.3% → 100%` (finds all `148/148` dependents & `21/21` covering test suites on `Pipeline.ts` vs `12/148` with `Grep`)

**Install once at user scope (silent in uninitialized repos):**
```bash
claude plugin marketplace add jmclaughlin724/ast-codemap
claude plugin install --scope user ast-codemap@ast-codemap
```
Then run `codemap init --local` (zero repo footprint) or `codemap init` (team `.codemap.toml`) inside any TS/JS, Rust, Python, Go, or SQL repo. No Rust toolchain required — the plugin launcher auto-downloads and SHA-256-verifies the prebuilt binary.

Repo: https://github.com/jmclaughlin724/ast-codemap
Benchmarks & docs: https://jmclaughlin724.github.io/ast-codemap/benchmarks
```

---

## 2. Nous Hermes Agent (Nous Research Discord `#hermes` / `#showcase`)

> **Why this converts well:** `ast-codemap` ships a native portable `Agent Plugins v1` bundle (`plugin.json` + `mcp.json` + `skills/ast-codemap/SKILL.md` + `codemap hook --agent hermes`) and achieved its **largest total token reduction (−65.4%)** on Hermes `v0.22.4` (`glm-5.3`).

```markdown
Shipped **ast-codemap v0.3.1** as a portable **Agent Plugins v1** package for **Nous Hermes Agent** (`hermes plugins install jmclaughlin724/ast-codemap`).

It gives Hermes a 100% local Rust + SQLite v3 AST import graph, PageRank architecture hubs, exact transitive blast radius, covering tests, `CODEOWNERS`, and rename-aware git co-change coupling across TypeScript, JavaScript, Rust, Python, Go, and SQL — zero cloud calls, zero daemon.

**Headless Hermes `v0.22.4` (`glm-5.3`) A/B results on `facebook/react` (4,584 files):**
- Total tokens: `396,788 → 137,345` (**−65.4%**, 2.9× fewer tokens)
- Fresh + output tokens: `170,228 → 66,689` (**−60.8%**)
- Wall time: `860.3s → 357.8s` (**2.4× faster** — Symbol Lookup ran **4.7× faster**, −78.8% tokens)

**Install:**
```bash
hermes plugins install jmclaughlin724/ast-codemap
hermes plugins enable ast-codemap
```
Hooks also wire cleanly to `pre_llm_call` (`codemap hook --agent hermes session-start`) and `post_tool_call` (`codemap hook --agent hermes post-edit`).

Repo: https://github.com/jmclaughlin724/ast-codemap
Full benchmark methodology & scripts: https://jmclaughlin724.github.io/ast-codemap/benchmarks
```

---

## 3. OpenAI Codex Community / Forum Showcase

```markdown
**ast-codemap v0.3.1 — Local Rust AST blast-radius, covering tests & git co-change plugin for OpenAI Codex**

When Codex researches a large monorepo with read-only shell grep loops, indirect imports behind `index.ts` barrels and workspace packages force multi-turn scans that still miss most callers.

`ast-codemap` parses TS/JS, Rust, Python, Go, and SQL plus git history into a local SQLite v3 index (~36 ms incremental resync on `facebook/react`) and ships a native `.codex-plugin` + `.agents/plugins/marketplace.json` bundle plus a strict `--agent codex` hook adapter (handles `apply_patch` `*** Update File:` headers).

**Headless `codex exec` A/B results on `facebook/react` (4,584 files):**
- Blast Radius (`Pipeline.ts`): `161.3k → 68.9k` tokens (**−57.3%**, **3.1× faster**: `63.9s → 20.6s`)
- Multi-task aggregate: `324.2k → 184.1k` tokens (**−43.2%**, **2.7× faster**: `118.0s → 44.2s`)
- Wire-size bonus: we tuned `codemap mcp` specifically after noticing Codex serializes both `content` and `structuredContent`, shrinking `repo_map` RPC payloads `7.4×` (`103.3 KB → 14.0 KB`).

**Install:**
```bash
codex plugin marketplace add jmclaughlin724/ast-codemap
codex plugin add ast-codemap@ast-codemap
```
Repo & docs: https://github.com/jmclaughlin724/ast-codemap · https://jmclaughlin724.github.io/ast-codemap/integrations
```

---

## 4. Google Antigravity Community Showcase

```markdown
**ast-codemap v0.3.1 — Native Antigravity plugin for instant AST blast radius, PageRank hubs & git co-changes**

`ast-codemap` ships a native `.antigravity-plugin/plugin.json` bundle, 7 read-only MCP tools, and an `--agent antigravity` hook adapter backed by a single local Rust + SQLite v3 binary (`0` cloud bytes).

**Headless `agy` (`gemini-4-neon-high`) A/B results on `facebook/react` (4,584 files):**
- Blast Radius (`Pipeline.ts`): `421.9k → 119.9k` tokens (**−71.6%**, **4.0× faster**: `259.2s → 64.8s`, `3 → 0` disk spillovers)
- 3-task aggregate: `888.4k → 510.4k` tokens (**−42.5%**), **237.2s faster**, ground-truth recall **`60% → 100%`**

**Install:**
```bash
git clone https://github.com/jmclaughlin724/ast-codemap.git ~/.local/share/ast-codemap
agy plugin validate ~/.local/share/ast-codemap
agy plugin install ~/.local/share/ast-codemap
```
Docs & reproducible benchmarks: https://jmclaughlin724.github.io/ast-codemap/benchmarks
```

---

## 5. Cursor, Windsurf, Cline & Zed Community Forum Recipes

### Title
`Give Cursor / Zed an instant local AST blast-radius, covering-test, and git co-change graph (single Rust binary, 0 cloud bytes)`

### Body
```markdown
If you work in a medium-to-large TypeScript, Rust, Python, Go, or SQL repo, you've probably seen your agent grep for a filename, miss everything imported through `index.ts` barrels or workspace packages, and skip half the relevant tests.

I built **ast-codemap** (`MIT`, pure Rust + local SQLite v3, ~36 ms incremental sync across 4,584 files in `facebook/react`) to give any MCP editor exact answers in one tool call:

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

What it adds alongside your editor's LSP:
- `repo_map` — PageRank-ranked architecture hubs with compact public signatures (`155×` fewer tokens than reading a package)
- `impact` — Exact direct + transitive blast radius, all covering tests, and `CODEOWNERS` reviewers
- `file_context` — Imports, dependents, tests, and rename-aware git co-change files (catches `.sql` migrations, `.proto`, and config pairs that never share code identifiers)
- `diagnostics` — Load-time import cycles (ignores `import type`) and `.codemap.toml` `[[boundaries]]` checks

Repo & reproducible `facebook/react` benchmarks: https://github.com/jmclaughlin724/ast-codemap
```
