# Tier 2 Launch: Tailored Reddit Posts (Subreddit-Native)

> **Golden Rule:** Never cross-post identical text across subreddits. Stagger these over 10–14 days and match each community's technical focus.

---

## 1. `r/ClaudeCode` & `r/ClaudeAI`

- **Best Media:** Upload `marketing/assets/videos/agent-race-grafana-1080p.mp4` (or `02-headless-agent-scorecard.png`)
- **Title:** `I built a local Rust AST + git graph plugin for Claude Code — fewer turns and fewer tokens on grafana/grafana`
- **Body:**

````markdown
I got tired of watching Claude Code burn turn after turn of `Glob`/`Grep`/`Read` figuring out what breaks when editing a file — and still missing indirect callers behind intermediate layers and many of the relevant test suites.

So I built **ast-codemap** (`v0.5.3`, MIT, pure Rust + local SQLite WAL) as a native Claude Code marketplace plugin with **7 read-only MCP tools** and **automatic lifecycle hooks** (`SessionStart`, `PreToolUse`, `PostToolUse`, `FileChanged`, `SessionEnd`).

### What happens on a real monorepo (`grafana/grafana`)

When asked for the blast radius and covering tests of `rule-row/FolderPath.tsx`, default Claude Code searched and read files across a dozen turns and burned hundreds of thousands of tokens.

With `ast-codemap` enabled:

- **Blast Radius:** far fewer turns and tool calls, and fewer tokens
- **3-task aggregate (Blast Radius + Package Map + Symbol Lookup):**
  - Turns and tool calls: **far fewer**
  - Total tokens: **lower**
  - Wall time: **shorter**
- Every run's tokens, turns, duration, and recall: https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks

### Why hooks matter (not just MCP)

Pure MCP servers wait for Claude to remember to call a tool. `ast-codemap` injects:

1. **`SessionStart`**: Top PageRank architectural hubs, workspace build/test commands, and `CODEOWNERS`.
2. **`PreToolUse`**: Before Claude edits a file, a compact note warns it of direct/transitive dependents, covering test suites, owners, and historically coupled non-code files (`.sql` migrations, configs).
3. **`PostToolUse`**: Checks for newly introduced broken internal imports or `.codemap.toml` `[[boundaries]]` violations right after the edit (with full load-time cycle checks in `codemap diagnostics`).

Hook timings are in the engine microbenchmarks: https://jmclaughlin724.github.io/ast-codemap/benchmarks#engine-microbenchmarks

### Install once at user scope (silent in uninitialized repos)

```bash
claude plugin marketplace add jmclaughlin724/ast-codemap
claude plugin install --scope user ast-codemap@ast-codemap
```

No Rust toolchain needed — on macOS and Linux the plugin launcher auto-downloads and SHA-256-verifies the prebuilt binary (on Windows, install the prebuilt binary via `install.ps1` and configure standalone `"command": "codemap"` MCP or Codex `hooks.json` `commandWindows`). Then opt in per repo with `codemap init --local` (gitignored, zero repo footprint) or `codemap init` (committed `.codemap.toml`).

Supports **TypeScript, JavaScript, Rust, Python, and Go** (plus `sqlx::query_file*!`, `include_str!`, and `//go:embed` edges plus rename-aware git co-change history for `.sql` and all other tracked files), fully locally with zero cloud bytes.

- Repo: https://github.com/jmclaughlin724/ast-codemap
- Full benchmarks & CLI isolation flags: https://jmclaughlin724.github.io/ast-codemap/benchmarks
````

---

## 2. `r/rust`

- **Best Media:** `marketing/assets/images/04-ecosystem-architecture.png`
- **Title:** `ast-codemap v0.5.3: Building a fast polyglot AST, LSP diagnostics, and git co-change graph in pure Rust (#![forbid(unsafe_code)])`
- **Body:**

```markdown
I just tagged **v0.5.3** of [`ast-codemap`](https://github.com/jmclaughlin724/ast-codemap) ([crates.io](https://crates.io/crates/ast-codemap)), a local CLI (`codemap`), MCP server (`rmcp`), diagnostics LSP (`codemap lsp`), and agent hook engine that indexes TypeScript, JavaScript, Rust, Python, and Go repositories (plus `CODEOWNERS` and git co-changes for every tracked file) into a single local SQLite WAL database (`index-v10.sqlite3`) so AI coding agents stop burning tokens on blind `Glob`/`Grep` loops.

I wanted to share the Rust architecture and a few fun crate/systems details from building it:

### Stack & Engine Design

- **Zero `unsafe` & strict cast lints:** `#![forbid(unsafe_code)]` plus `as_conversions = "deny"` and all `clippy::cast_*` lints denied in `Cargo.toml`.
- **Parsers & Resolvers (parallelized via `rayon`):**
  - **TS/JS:** `oxc` (AST + semantic + isolated declaration skeletons + `import type` separation) + `oxc_resolver`. Real-world monorepos like `grafana/grafana` and `microsoft/vscode` without `node_modules` rely on `tsconfig.json` `"paths"` / `"baseUrl"` and `"extends"` chains that reference uninstalled packages. Adding a clean fallback keeps relative imports, barrel `index.ts` symbol filtering, ESM `.js`→`.ts` aliases, and workspace `package.json` `"exports"` resolving without `npm install`.
  - **Rust / Python / Go:** `tree-sitter` grammars + `cargo_metadata` / `pyproject-toml` / `gomod-parser` (`go.mod`) manifests.
  - **Cross-language embeds & `.sql` tracking:** `.sql` and other non-code files are tracked without a brittle SQL parser — Rust `sqlx::query_file*!` / `include_str!` / `include_bytes!` and Go `//go:embed` link source files directly to embedded `.sql` and asset files in the blast-radius graph.
  - **Git history & coupling:** `gix` (pure-Rust gitoxide) chronological commit walk with rename preservation across `git mv` so `.rs`/`.ts` ↔ `.sql` co-changes survive refactors.
  - **Graph & storage:** `petgraph` weighted PageRank + Tarjan SCC (load-time edges only — avoids false positives on TypeScript's `import type` statements), persisted in bundled `rusqlite` SQLite WAL (`index-v10.sqlite3`).

### Criterion 0.8.2 Benchmarks on `grafana/grafana`

The [engine microbenchmarks](https://jmclaughlin724.github.io/ast-codemap/benchmarks#engine-microbenchmarks) list each median, and the [test environment](https://jmclaughlin724.github.io/ast-codemap/benchmarks#test-environment-isolation-flags-and-reproduction) names the machine:

| Benchmark                                 | What it measures                                           |
| ----------------------------------------- | ---------------------------------------------------------- |
| `index/first_sync` (cold)                 | Full parallel index into SQLite WAL                        |
| `index/resync_unchanged`                  | `mtime` stat check of an unchanged work tree               |
| `graph/load_and_pagerank`                 | Weighted PageRank across the import graph                  |
| `hooks/pre_edit_repeat`                   | Subprocess fast-path                                       |
| `hooks/post_edit_unchanged`               | Incremental broken-import + `.codemap.toml` boundary check |
| `codeowners/owners_of_every_tracked_file` | Every tracked file against the `CODEOWNERS` rules          |

Install via `brew install jmclaughlin724/tap/ast-codemap`, `cargo install ast-codemap`, or `cargo binstall ast-codemap` (prebuilt SHA-256 releases for macOS/Linux/Windows x86_64 & arm64). Reproducible benchmarks: `cargo run --release --example agent_vs_codemap` and `cargo bench --bench codemap`.

Repo: https://github.com/jmclaughlin724/ast-codemap · Docs: https://jmclaughlin724.github.io/ast-codemap/how-it-works
```

### Bonus: _This Week in Rust_ (`users.rust-lang.org` Crate of the Week + TWiR PR)

```markdown
**Crate of the Week nomination:** [`ast-codemap`](https://crates.io/crates/ast-codemap) (`codemap` CLI) — a `#![forbid(unsafe_code)]` Rust CLI, diagnostics LSP, and MCP server combining `oxc`, `tree-sitter`, `gix`, `petgraph`, and `rusqlite` to build fast local AST import graphs, PageRank repo maps, blast-radius analysis, and git co-change coupling for AI coding agents across TS/JS, Rust, Python, and Go.
```

---

## 3. `r/LocalLLaMA`

- **Best Media:** `marketing/assets/images/02-headless-agent-scorecard.png`
- **Title:** `Cutting open-weights coding agent token burn on grafana/grafana with a local Rust + SQLite AST map — fully offline`
- **Body:**

```markdown
If you run local or open-weights coding models (GLM, Qwen, DeepSeek, Llama, etc.) inside agent harnesses like **Nous Hermes Agent**, context bloat from multi-turn `Glob`/`Grep`/`Read` loops kills both speed and answer quality fast.

I built **ast-codemap** (`MIT`, single local Rust + SQLite WAL binary, zero cloud calls, zero daemon) to replace blind text search with exact structural queries over a local AST + git graph (TypeScript, JS, Rust, Python, and Go, plus `.sql`/config embeds and git co-changes).

### Headless Nous Hermes Agent A/B results on `grafana/grafana`

Running identical tasks (Blast Radius, Package Map, Symbol Lookup) with default file tools vs. `ast-codemap`:

- **Total tokens:** far fewer
- **Fresh + output tokens:** far fewer
- **Wall time:** shorter
- **Blast Radius (`FolderPath.tsx`):** largest single-task token reduction and speedup

The agent table lists the Hermes version, its model, and every figure: https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks

### Why it helps smaller context windows so much

- **Package orientation (`public/app/features/alerting/unified`):** Reading the raw source floods the context window. `codemap map --focus` returns the top PageRank hubs with stripped declaration skeletons in a tiny fraction of the tokens.
- **Pre-edit blast radius (`FolderPath.tsx`):** `Grep` + direct reads still miss most callers and pull in unrelated Go/provisioning hits. `codemap` returns the dependents and covering tests it resolves through imports in a compact `PreToolUse` note that uses far fewer tokens.
- **Zero embeddings/GPU needed:** Pure deterministic AST + `gix` git history in one local SQLite file with a fast incremental sync.

The payload table lists the bytes and tokens of each call: https://jmclaughlin724.github.io/ast-codemap/benchmarks#1-single-call-payload-footprint-bytes--bpe-tokens

Ships natively as a portable Agent Plugins v1 package for Hermes (`hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap && hermes plugins enable ast-codemap`), plus standard stdio MCP (`codemap mcp`) for any local agent harness.

Repo & reproducible benchmarks: https://github.com/jmclaughlin724/ast-codemap · https://jmclaughlin724.github.io/ast-codemap/benchmarks
```

---

## 4. `r/ChatGPTCoding` / `r/cursor` / `r/AI_Agents`

- **Best Media:** `marketing/assets/images/01-anatomy-missed-blast-radius.png`
- **Title:** `We benchmarked 3 AI coding agents on grafana/grafana: why Grep misses most of the blast radius (and a fully local Rust MCP server that fixes it)`
- **Body:**

````markdown
Have you noticed coding agents confidently edit a shared module, run the one test file they guessed by filename, and miss the broken files downstream?

We measured why on **`grafana/grafana`** (plus scaling checks on `microsoft/vscode`) by comparing default `Glob`/`Grep`/`Read` search against a local AST + git import graph (**ast-codemap**, MIT, Rust + SQLite):

- **Blast Radius (`rule-row/FolderPath.tsx`):** Repo-wide `Grep "FolderPath"` missed most of the real dependents and returned dozens of false alarms across Go and provisioning files. Most real callers import through intermediate components, barrels, and route views without ever containing `"FolderPath"`.
- **Covering Tests:** `Glob "*folderpath*test*"` missed nearly every real covering Jest suite.
- **Core Architecture Hubs:** Looking for `*index*`/`*Entrypoint*` files missed every top `alerting/unified` hub; weighted PageRank finds almost all of the top hubs with a tiny fraction of the tokens of reading the tree.

Every count, ratio, and timing: https://jmclaughlin724.github.io/ast-codemap/benchmarks#itemized-5-task-accuracy-and-noise-breakdown

### Live Headless A/B Token Savings Across 3 Agents

- **Claude Code:** far fewer total tokens and turns · much faster
- **Google Antigravity:** far fewer total tokens · faster · complete oracle recall
- **Nous Hermes:** far fewer total tokens · faster · higher oracle recall

Per-agent figures: https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks

Works with **Cursor, Windsurf, Cline, Zed** via standard stdio MCP (`codemap mcp`) and `codemap lsp`, and ships native plugins for **Claude Code**, **OpenAI Codex**, and **Google Antigravity** (with lifecycle hooks) plus **Nous Hermes Agent** (portable Agent Plugins v1 MCP + skill). Indexes TS/JS, Rust, Python, and Go (plus `.sql` and config embeds/co-changes), fully locally (zero cloud bytes).

One-line CLI install (no Rust needed):

```bash
brew install jmclaughlin724/tap/ast-codemap
# or: curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.sh | sh
```

Then run `codemap init --local` in any repo.

Repo & copy-paste AI agent setup prompts: https://github.com/jmclaughlin724/ast-codemap
````

---

## 5. `r/programming` & `r/ExperiencedDevs`

- **Format:** Link post to your published copy of `flagship-benchmark-article.md` (with a concise 1-paragraph technical summary comment — never a product pitch).
- **Title:** `We Headlessly Benchmarked 3 AI Coding Agents on grafana/grafana: Why Grep Misses Most of the Blast Radius`
- **First Comment:**

```markdown
Author here. Rather than arguing abstractly about MCP tools vs. built-in `Glob`/`Grep`, we wrote a reproducible headless harness that runs real coding agent CLIs (Claude Code, Google Antigravity, and Nous Hermes, with OpenAI Codex also supported via `--only codex`) against a pinned commit of `grafana/grafana` with native API token telemetry.

Even if you never use our tool (`ast-codemap`), the most generally useful lessons for anyone building MCP servers or agent tooling were: (1) inline response size budgeting prevents silent disk-spillover turn explosions, (2) deferred ToolSearch and isolated profiles prevent turn-1 schema bloat from masking real savings, and (3) real monorepos need barrel symbol filtering, `tsconfig` path resolution without `node_modules`, and `import type` separation or static graphs produce as much noise as regex grep.

Happy to discuss methodology, edge cases, or how this compares to LSP/SCIP.
```
