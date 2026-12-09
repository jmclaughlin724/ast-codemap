# Tier 2 Launch: Tailored Reddit Posts (Subreddit-Native)

> **Golden Rule:** Never cross-post identical text across subreddits. Stagger these over 10–14 days and match each community's technical focus.

---

## 1. `r/ClaudeCode` & `r/ClaudeAI`

- **Best Media:** Upload `marketing/assets/videos/agent-race-react-1080p.mp4` (or `02-headless-4-agent-scorecard.png`)
- **Title:** `I built a local Rust AST + git graph plugin for Claude Code — cut Opus turns from 27 → 7 (−47% cost, 100% recall) on facebook/react`
- **Body:**

````markdown
I got tired of watching Claude Code burn 10+ `Glob`/`Grep`/`Read` turns figuring out what breaks when editing a file — and still missing indirect callers behind `index.ts` barrels and half the relevant test suites.

So I built **ast-codemap** (`v0.3.1`, MIT, pure Rust + local SQLite v3) as a native Claude Code marketplace plugin with **7 read-only MCP tools** and **automatic lifecycle hooks** (`SessionStart`, `PreToolUse`, `PostToolUse`).

### What happens on a real monorepo (`facebook/react`, 4,584 source files)

When asked for the blast radius and covering tests of `Entrypoint/Pipeline.ts`, default `claude -p` (`claude-opus-5-5`) spent **35.7s**, **9 tool calls**, and **`$0.22`**, then had to stop at the round cap saying _"the transitive graph is too big to count exactly"_ (**43% recall** — missed 136/148 indirect dependents behind `Entrypoint/index.ts` and workspace exports).

With `ast-codemap` enabled:

- **Blast Radius:** `16.9s` (**2.1× faster**), **2 calls**, **`$0.13`** (`−43.8%` tokens), **100% recall** (`148/148` dependents + `21/21` covering test suites)
- **3-task aggregate (Blast Radius + Package Map + Symbol Lookup):**
  - Turns: **`27 → 7`** (`24 → 4` tool calls)
  - Total tokens: **`174.7k → 99.0k` (−43.3%)**
  - API cost: **`$0.56 → $0.30` (−47%)**
  - Wall time: **`104.1s → 40.1s` (2.6× faster)**
  - Ground-truth recall: **`54.3% → 100%`**

### Why hooks matter (not just MCP)

Pure MCP servers wait for Claude to remember to call a tool. `ast-codemap` injects:

1. **`SessionStart` (`175.6 ms`)**: Top PageRank architectural hubs, workspace build/test commands, and `CODEOWNERS`.
2. **`PreToolUse` (`4.1 ms`, `455` tokens)**: Before Claude edits a file, warns it of direct/transitive dependents, covering test suites, owners, and historically coupled non-code files (`.sql` migrations, configs).
3. **`PostToolUse` (`9.9 ms`)**: Checks for new load-time import cycles (ignoring `import type`), broken internal imports, or `.codemap.toml` `[[boundaries]]` violations right after the edit.

### Install once at user scope (silent in uninitialized repos)

```bash
claude plugin marketplace add jmclaughlin724/ast-codemap
claude plugin install --scope user ast-codemap@ast-codemap
```
````

No Rust toolchain needed — the plugin launcher auto-downloads and SHA-256-verifies the prebuilt binary for macOS, Linux, or Windows. Then opt in per repo with `codemap init --local` (gitignored, zero repo footprint) or `codemap init` (committed `.codemap.toml`).

Supports **TypeScript, JavaScript, Rust, Python, Go, and SQL** (plus `sqlx::query_file!` and `//go:embed` cross-language edges), 100% locally with 0 cloud bytes.

- Repo: https://github.com/jmclaughlin724/ast-codemap
- Full benchmarks & CLI isolation flags: https://jmclaughlin724.github.io/ast-codemap/benchmarks

````

---

## 2. `r/rust`
- **Best Media:** `marketing/assets/images/04-ecosystem-architecture.png`
- **Title:** `ast-codemap v0.3.1: Building a sub-second polyglot AST, SQL, and git co-change graph in pure Rust (#![forbid(unsafe_code)])`
- **Body:**

```markdown
I just tagged **v0.3.1** of [`ast-codemap`](https://github.com/jmclaughlin724/ast-codemap) ([crates.io](https://crates.io/crates/ast-codemap)), a local CLI (`codemap`), MCP server (`rmcp`), and agent hook engine that indexes TypeScript, JavaScript, Rust, Python, Go, and SQL repositories into a single local SQLite v3 database so AI coding agents stop burning tokens on blind `Glob`/`Grep` loops.

I wanted to share the Rust architecture and a few fun Crate/systems details from building it:

### Stack & Engine Design
- **Zero `unsafe` & strict cast lints:** `#![forbid(unsafe_code)]` plus `as_conversions = "deny"` and all `clippy::cast_*` lints denied in `Cargo.toml`.
- **Parsers & Resolvers (parallelized via `rayon`):**
  - **TS/JS:** `oxc` (AST + semantic + isolated declaration skeletons + `import type` separation) + `oxc_resolver`. One tricky real-world bug we hit on `facebook/react`: fresh checkouts without `node_modules` fail `tsconfig.json` `"extends"` (e.g. `@tsconfig/strictest/tsconfig.json`). Adding a clean fallback keeps relative imports, barrel `index.ts` symbol filtering, ESM `.js`→`.ts` aliases, and workspace `package.json` `"exports"` resolving without `npm install`.
  - **Rust / Python / Go:** `tree-sitter` grammars + `cargo_metadata` / `pyproject-toml` / `go.work` workspace manifests.
  - **SQL (new in v0.3):** `sqlparser` multi-dialect DDL & CTE-scope-aware catalog extractor (9 dialects + `auto`), plus **cross-language edges** linking Rust `sqlx::query_file*!` / `include_str!` / `include_bytes!` and Go `//go:embed` directly into the blast-radius graph.
  - **Git history & coupling:** `gix` (pure-Rust gitoxide) chronological commit walk with rename preservation across `git mv` so `.rs`/`.ts` ↔ `.sql` co-changes survive refactors.
  - **Graph & storage:** `petgraph` weighted PageRank + Tarjan SCC (load-time edges only — avoids false positives on React's 1,321 `import type` statements), persisted in bundled `rusqlite` SQLite v3 WAL.

### Criterion 0.8.2 Numbers on `facebook/react` (4,584 AST / 7,164 tracked files, Apple M4 Max)
| Benchmark | Median | Notes |
| --- | --- | --- |
| `index/first_sync` (cold) | **868.3 ms** | ~5,280 files/s, 8,380 edges, 12.0 MiB SQLite v3 |
| `index/resync_unchanged` | **36.4 ms** | ~126,000 files/s `mtime` stat check |
| `graph/load_and_pagerank` | **7.58 ms** | Weighted PageRank across 4,584 nodes |
| `hooks/pre_edit_repeat` | **4.08 ms** | Subprocess fast-path |
| `hooks/post_edit_unchanged` | **9.93 ms** | Incremental cycle + `.codemap.toml` boundary check |
| `codeowners/all_tracked` | **3.01 ms** | 7,280 files against 612 `CODEOWNERS` rules |

Install via `brew install jmclaughlin724/tap/ast-codemap`, `cargo install ast-codemap`, or `cargo binstall ast-codemap` (prebuilt SHA-256 releases for macOS/Linux/Windows x86_64 & arm64). Reproducible benchmarks: `cargo run --release --example agent_vs_codemap` and `cargo bench --bench codemap`.

Repo: https://github.com/jmclaughlin724/ast-codemap · Docs: https://jmclaughlin724.github.io/ast-codemap/how-it-works
````

### Bonus: _This Week in Rust_ (`users.rust-lang.org` Crate of the Week + TWiR PR)

```markdown
**Crate of the Week nomination:** [`ast-codemap`](https://crates.io/crates/ast-codemap) (`codemap` CLI) — a `#![forbid(unsafe_code)]` Rust CLI and MCP server combining `oxc`, `tree-sitter`, `sqlparser`, `gix`, `petgraph`, and `rusqlite` to build sub-second local AST import graphs, PageRank repo maps, blast-radius analysis, and git co-change coupling for AI coding agents across TS/JS, Rust, Python, Go, and SQL.
```

---

## 3. `r/LocalLLaMA`

- **Best Media:** `marketing/assets/images/02-headless-4-agent-scorecard.png`
- **Title:** `Cutting open-weights coding agent token burn by 65.4% (397k → 137k on facebook/react) with a local Rust + SQLite AST map — 100% offline`
- **Body:**

```markdown
If you run local or open-weights coding models (GLM, Qwen, DeepSeek, Llama, etc.) inside agent harnesses like **Nous Hermes Agent**, context bloat from multi-turn `Glob`/`Grep`/`Read` loops kills both speed and answer quality fast.

I built **ast-codemap** (`MIT`, single local Rust + SQLite v3 binary, zero cloud calls, zero daemon) to replace blind text search with exact structural queries over a local AST + git graph (TypeScript, JS, Rust, Python, Go, and SQL).

### Headless Nous Hermes Agent (`v0.22.4` + `glm-5.3`) A/B results on `facebook/react` (4,584 files)

Running identical tasks (Blast Radius, Package Map, Symbol Lookup) with default file tools vs. `ast-codemap`:

- **Total tokens:** `396,788 → 137,345` (**−65.4%**, 2.9× fewer tokens)
- **Fresh + output tokens:** `170,228 → 66,689` (**−60.8%**)
- **Wall time:** `860.3s → 357.8s` (**2.4× faster**)
- **Symbol Lookup (`Environment`):** `119.4k → 25.3k` tokens (**−78.8%**), **`300.1s → 63.5s` (4.7× faster)**

### Why it helps smaller context windows so much

- **Package orientation (`babel-plugin-react-compiler/src`, 131 files):** Raw source is `378,667` tokens (`1.68 MB`). `codemap map --focus` returns the top PageRank hubs with stripped declaration skeletons in **`2,436` tokens** (**155.4× smaller**).
- **Pre-edit blast radius (`Pipeline.ts`):** `Grep` + direct reads burn `19,899` tokens and still miss 92% of callers (`12/148`). `codemap` returns all `148/148` dependents + `21/21` covering tests in **`455` tokens** (**43.7× smaller**).
- **Zero embeddings/GPU needed:** Pure deterministic AST + `gix` git history in a `12 MiB` SQLite file (~36 ms incremental sync).

Ships natively as a portable Agent Plugins v1 package for Hermes (`hermes plugins install jmclaughlin724/ast-codemap && hermes plugins enable ast-codemap`), plus standard stdio MCP (`codemap mcp`) for any local agent harness.

Repo & reproducible benchmarks: https://github.com/jmclaughlin724/ast-codemap · https://jmclaughlin724.github.io/ast-codemap/benchmarks
```

---

## 4. `r/ChatGPTCoding` / `r/cursor` / `r/AI_Agents`

- **Best Media:** `marketing/assets/images/01-anatomy-missed-blast-radius.png`
- **Title:** `We benchmarked 4 AI coding agents on facebook/react: why Grep misses 92% of blast radius (and a 100% local Rust MCP server that fixes it)`
- **Body:**

````markdown
Have you noticed coding agents confidently edit a shared module, run 1 test file they guessed by filename, and miss 15 other broken files downstream?

We measured why on **`facebook/react`** (4,584 files) by comparing default `Glob`/`Grep`/`Read` search against a local AST + git import graph (**ast-codemap**, MIT, Rust + SQLite):

- **Blast Radius (`Entrypoint/Pipeline.ts`):** Repo-wide `Grep "Pipeline"` found **`12 / 148`** dependents (`8.1%`) plus 27 false alarms in docs/comments. 136 real callers import through `Entrypoint/index.ts` barrels or workspace package exports without ever containing `"Pipeline"`.
- **Covering Tests:** `Glob "*pipeline*test*"` found **`0 / 21`** real test suites (`Grep` found `3 / 21`).
- **Core Architecture Hubs:** Looking for `*index*`/`*Entrypoint*` files hit **`2 / 10`** real compiler hubs; weighted PageRank hits **`10 / 10`** in 7.6 ms (`155×` fewer tokens than reading the package).

### Live Headless A/B Token Savings Across 4 Agents

- **Nous Hermes (`glm-5.3`):** **−65.4%** total tokens · **2.4× faster**
- **Claude Code (`claude-opus-5-5`):** **−43.3%** total tokens (`27 → 7` turns, `−47%` cost) · **2.6× faster** · `54% → 100%` recall
- **OpenAI Codex:** **−43.2%** total tokens (`−57.3%` on Blast Radius) · **2.7× faster**
- **Google Antigravity:** **−42.5%** total tokens (`−71.6%` / **4.0× faster** on Blast Radius) · `60% → 100%` recall

Works with **Cursor, Windsurf, Cline, Zed** via standard stdio MCP (`codemap mcp`), and ships native plugins + automatic `PreToolUse`/`PostToolUse` hooks for **Claude Code, OpenAI Codex, Antigravity, and Hermes**. Supports TS/JS, Rust, Python, Go, and SQL, 100% local (`0` cloud bytes).

One-line CLI install (no Rust needed):

```bash
brew install jmclaughlin724/tap/ast-codemap
# or: curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.sh | sh
```
````

Then run `codemap init --local` in any repo.

Repo & copy-paste AI agent setup prompts: https://github.com/jmclaughlin724/ast-codemap

````

---

## 5. `r/programming` & `r/ExperiencedDevs`
- **Format:** Link post to your published copy of `flagship-benchmark-article.md` (with a concise 1-paragraph technical summary comment — never a product pitch).
- **Title:** `We Headlessly Benchmarked 4 AI Coding Agents on facebook/react: Why Grep Misses 92% of Blast Radius`
- **First Comment:**
  ```markdown
  Author here. Rather than arguing abstractly about MCP tools vs. built-in `Glob`/`Grep`, we wrote a reproducible headless harness that runs 4 coding agent CLIs (Claude Code, OpenAI Codex, Google Antigravity, and Nous Hermes) against a pinned commit of `facebook/react` (`edae846a9a`, 4,584 files) with native API token telemetry.

  Even if you never use our tool (`ast-codemap`), the most generally useful lessons for anyone building MCP servers or agent tooling were: (1) inline response size budgeting prevents silent disk-spillover turn explosions, (2) some clients (like Codex) serialize *both* `content` and `structuredContent` on the wire, and (3) real monorepos need barrel symbol filtering and `import type` separation or static graphs produce as much noise as regex grep.

  Happy to discuss methodology, edge cases, or how this compares to LSP/SCIP.
````
