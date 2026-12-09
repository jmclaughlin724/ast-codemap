# We Headlessly Benchmarked 4 AI Coding Agents on `facebook/react`: Why `Grep` Misses 92% of Blast Radius (and Fixing It in 4 ms with Rust + SQLite)

> _Every number in this post was measured directly on pinned `facebook/react` (`edae846a9a`, 4,584 AST source files / 7,164 tracked work-tree files) using open-source, reproducible harnesses (`examples/agent_vs_codemap.rs`, `scripts/bench-headless-agents.mts`, and `benches/codemap.rs`)._

When an AI coding agent misses a downstream caller, forgets to run the right test suite, or spends 15 turns reading files before writing a single line of code, it is tempting to blame the model.

More often, the culprit is how we make the model explore repositories.

Out of the box, **Claude Code**, **OpenAI Codex**, **Google Antigravity**, and **Nous Hermes Agent** research codebases with three primitives: `Glob` (filename guesses), `Grep` (raw regex text search), and `Read` (loading entire files into context). On a toy 10-file project, regex search looks fine. On a modern monorepo with `index.ts` re-export barrels, `tsconfig.json` path aliases, workspace `package.json` exports, `import type` edges, and `.sql` migrations, raw text search silently drops the exact dependencies that matter most.

To quantify that failure mode — and verify whether a deterministic local AST + git graph actually saves tokens and wall-clock time across real agent loops — we built [**ast-codemap**](https://github.com/jmclaughlin724/ast-codemap) (`v0.3.1`, MIT, pure Rust + SQLite v3) and benchmarked it head-to-head against default agent search on **`facebook/react`**.

---

## 1. The `Pipeline.ts` Failure Mode: Why `Grep` Misses 92% of Blast Radius

Consider a routine engineering task inside `facebook/react`: you are about to modify `compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts`, and you ask your coding agent:

> _"Determine the blast radius of editing `Entrypoint/Pipeline.ts`: (1) total count of files that depend on it directly or transitively, (2) its direct importer file paths, and (3) all test suite files covering it directly or indirectly."_

Here is what default text search sees vs. the actual resolved import graph:

| Task & Target                                                  | Default Agent Baseline                            | True Hits Found                | False Alarms / Noise       | Missed                                     | With `ast-codemap`                | In-Process Time           |
| -------------------------------------------------------------- | ------------------------------------------------- | ------------------------------ | -------------------------- | ------------------------------------------ | --------------------------------- | ------------------------- |
| **Blast Radius** (`Pipeline.ts`, 148 dependents)               | Repo-wide `Grep "Pipeline"` (40 files)            | `12 / 148` (**8.1%**)          | 27 non-dependent files     | **136** indirect / cross-pkg callers       | **`148 / 148`** (100%, 0 noise)   | **38.1 ms**               |
| **Covering Tests** (`Pipeline.ts`, 21 suites)                  | `Glob "*pipeline*test*"` (2 files)                | `0 / 21` (**0.0%**)            | 2 error fixtures           | **21** real test suites                    | **`21 / 21`** (100%, 0 noise)     | **4.1 ms** (`PreToolUse`) |
| **Covering Tests** _(grep)_                                    | `Grep "Pipeline"` in compiler tests (4 files)     | `3 / 21` (**14.3%**)           | 1 non-covering test        | **18** indirect / cross-pkg suites         | **`21 / 21`** (100%, 0 noise)     | **4.1 ms** (`PreToolUse`) |
| **Core Architecture Hubs** (`compiler/src`, top 10)            | `Glob "*index*"` / `"*Entrypoint*"` (17 files)    | `2 / 10` (**20.0%**)           | 15 non-hub files           | **8** hubs (`HIR.ts`, `Environment.ts`, …) | **`10 / 10`** (100%, PageRank)    | **27.3 ms**               |
| **Symbol Lookup** (`Environment`, 34 AST defs)                 | `Grep -n "Environment"` (1,071 lines · 262 files) | `34` in 1,071 lines (**3.2%**) | 1,037 comments / callsites | Buried in 96.8% noise                      | **`34 / 34`** exact AST defs      | **2.8 ms**                |
| **Non-Code Co-Changes** (60-commit `.ts` ↔ `.sql` w/ `git mv`) | `Grep` across `.ts` files                         | `0 / 6` (**0.0%**)             | 0                          | **6** coupled `.sql` pairs                 | **`6 / 6`** (100%, `gix` history) | **0.7 ms**                |

Why did `Grep` miss **136 of 148 dependents** and **18 of 21 test suites**?

Because real TypeScript code rarely imports internal modules directly by leaf filename. Downstream callers — including multi-hop test suites like `DisjointSet-test.ts`, `CodegenReactiveFunction-test.ts`, `Logger-test.ts`, and `parseConfigPragma-test.ts`, plus cross-package workspace consumers — import through `Entrypoint/index.ts` re-export barrels or workspace `package.json` `"exports"` without ever mentioning `"Pipeline"` in their text.

Even when a default agent tries to trace barrels manually, it hits a brick wall. In our live headless run of **Claude Code (`claude-opus-5-5`)** without `ast-codemap`, Claude spent **35.7 seconds**, **9 tool calls**, **85,320 tokens**, and **`$0.22`**, before stopping at the round cap with:

> _"I couldn't get a fully verified total. Within the 6-round limit and without a crawler script, the transitive graph is too big to count exactly."_ (43% ground-truth recall.)

With `ast-codemap` wired in, the exact same Claude Code prompt finished in **16.9 seconds**, **2 tool calls**, **47,960 tokens** (**−43.8%**), and **`$0.13`**, with **100% recall**:

> _"Editing `Pipeline.ts` reaches **148 files**, through **4 direct importers**, with **21 files** listed as covering tests."_

---

## 2. Single-Call Context Payload Compression (`tiktoken`)

Before looking at full multi-turn sessions, we measured the exact UTF-8 byte size and BPE token count (`o200k_base` and `cl100k_base`) of what gets injected into context for each task on `facebook/react`:

| Task & Target                               | Default Baseline                            | Default `o200k` Tokens | `ast-codemap` Payload                       | `ast-codemap` `o200k` Tokens | Reduction                        |
| ------------------------------------------- | ------------------------------------------- | ---------------------- | ------------------------------------------- | ---------------------------- | -------------------------------- |
| **Blast Radius** (`Pipeline.ts`)            | Repo-wide `Grep` + direct reads (`81.6 KB`) | `19,899`               | `PreToolUse` hook (`2.1 KB`)                | **`455`**                    | **43.7× tokens · 39.4× bytes**   |
| **Package Map** (`compiler/src`, 131 files) | Reading all 131 files (`1.68 MB`)           | `378,667`              | `codemap map --focus --limit 15` (`9.4 KB`) | **`2,436`**                  | **155.4× tokens · 179.0× bytes** |
| **Symbol Lookup** (`Environment`)           | `git grep -n` (`141.5 KB`, 1,071 lines)     | `33,258`               | `codemap symbols Environment` (`5.7 KB`)    | **`1,161`**                  | **28.6× tokens · 25.0× bytes**   |

---

## 3. End-to-End Headless Multi-Agent A/B Benchmarks

Payload ratios alone don't prove an agent will actually spend fewer API tokens — poorly designed MCP servers can bloat system prompts, trigger redundant tool loops, or spill giant JSON blobs to disk.

So we wrote `scripts/bench-headless-agents.mts` to execute **4 real coding agent CLIs headlessly** on two identical checkouts of `facebook/react` (`edae846a9a`) — one clean baseline checkout using built-in `Glob`/`Grep`/`Read` tools, and one indexed checkout wired to `ast-codemap` — capturing each harness's native API token telemetry across three tasks (Blast Radius, Package Map, Symbol Lookup):

| Agent & Model                                          | Tasks                      | Total Session Tokens (Without → With) | Total Δ    | Fresh + Output Tokens            | Wall Time (Without → With)          | Recall         |
| ------------------------------------------------------ | -------------------------- | ------------------------------------- | ---------- | -------------------------------- | ----------------------------------- | -------------- |
| **Nous Hermes Agent** `v0.22.4` (`glm-5.3`)            | 3 / 3                      | `396,788 → 137,345`                   | **−65.4%** | `170,228 → 66,689` (**−60.8%**)  | `860.3s → 357.8s` (**2.4× faster**) | Exact graph    |
| **Claude Code** `2.1.339` (`claude-opus-5-5`)          | 3 / 3                      | `174,705 → 98,975`                    | **−43.3%** | `48,245 → 28,283` (**−41.4%**)   | `104.1s → 40.1s` (**2.6× faster**)  | `54.3% → 100%` |
| **OpenAI Codex** `0.172.0` (`codex exec`)              | 2 / 3 _(quota cap on 6/6)_ | `324,163 → 184,139`                   | **−43.2%** | `60,355 → 55,499` (−8.0%)        | `118.0s → 44.2s` (**2.7× faster**)  | Exact graph    |
| **Google Antigravity** `1.5.25` (`gemini-4-neon-high`) | 3 / 3                      | `888,384 → 510,378`                   | **−42.5%** | `265,085 → 158,179` (**−40.3%**) | `519.4s → 282.2s` (**1.8× faster**) | `60.0% → 100%` |

A few highlights from the per-task breakdown:

- **Claude Code** dropped from **27 → 7 LLM turns** (`24 → 4` tool calls), cutting total API cost **47%** (`$0.56 → $0.30`) while raising ground-truth recall from `54.3%` to **`100%`**.
- **Google Antigravity** cut Blast Radius tokens by **71.6%** (`421.9k → 119.9k`) and ran **4.0× faster** (`259.2s → 64.8s`), saving 237.2 seconds across the 3 tasks.
- **OpenAI Codex** cut Blast Radius tokens by **57.3%** (`161.3k → 68.9k`) and ran **3.1× faster** (`63.9s → 20.6s`).
- **Nous Hermes Agent** cut Symbol Lookup tokens by **78.8%** (`119.4k → 25.3k`) and ran **4.7× faster** (`300.1s → 63.5s`).

---

## 4. Three Practical Systems Lessons for Anyone Building MCP & Agent Tools

Even if you never install `ast-codemap`, running live headless A/B benchmarks across 4 harnesses taught us three concrete engineering lessons that didn't show up in unit tests:

### Lesson 1: Large MCP responses trigger silent disk-spillover loops

Early in benchmarking Google Antigravity, our `impact` and `repo_map` responses were verbose enough that the harness automatically spilled tool outputs to temporary files on disk — forcing the agent to spend extra turns reading chunks of its own MCP output back in. Tightening `codemap mcp` so inline `content[0].text` stays compact (`<= 9,500` chars) with strict `focus` filtering and per-file skeleton caps drove spillovers from **`3 → 0`** and turned a marginal Blast Radius speedup into a **−71.6% token / 4.0× wall-time win**.

### Lesson 2: Watch out for dual-channel MCP serialization (`content` + `structuredContent`)

The MCP specification allows returning both human-readable `content` and schema-validated `structuredContent`. During our OpenAI Codex `Package Map` run, fresh tokens unexpectedly _rose_ (`+39.3%`) even though total turns stayed low. Inspecting the RPC payloads revealed that Codex serialized _both_ `content` and `structuredContent` into the prompt context. Bounding the default `repo_map` budget to `10,000` chars shrank the combined dual-channel RPC payload **7.4×** (`103.3 KB → 14.0 KB` at `limit=5`).

### Lesson 3: Real-world static graphs need `node_modules`-free resolution, barrel filtering, and `import type` separation

Three edge cases separate a demo AST parser from one that survives production monorepos:

1. **Broken `tsconfig.json` `"extends"` in fresh clones:** In a fresh checkout of `facebook/react` without `node_modules`, `babel-plugin-react-compiler/tsconfig.json` extends `@tsconfig/strictest/tsconfig.json`, which isn't installed on disk. Falling back gracefully in `oxc_resolver` preserves relative imports, barrel `index.ts` re-exports, ESM `.js` → `.ts` extension aliases, and workspace `package.json` `"exports"` without requiring `npm install`.
2. **Pure barrel symbol filtering:** If `Entrypoint/index.ts` re-exports 20 modules, a naive file-level graph treats every consumer of `index.ts` as depending on all 20 modules. Filtering barrel edges by imported symbol names keeps blast radius exact with zero false alarms.
3. **Zero false cycles on type-only imports:** `facebook/react` contains **1,321 TypeScript `import type` statements**. Naive cycle detectors flag those as circular dependencies. Separating load-time edges from `import type` (and skipping Python `if TYPE_CHECKING:` blocks) keeps Tarjan SCC cycle checks noise-free.

---

## 5. Under the Hood: One Local Rust Binary, Zero Cloud Bytes

`ast-codemap` is written in `#![forbid(unsafe_code)]` Rust and compiles into a single local binary (`codemap`) with no background daemon, no network calls, and no telemetry:

- **Parsers & resolvers (`rayon`-parallel):** `oxc` + `oxc_resolver` (TS/JS), `tree-sitter` (Rust, Python, Go), `sqlparser` (9 SQL dialects + cross-language `sqlx::query_file*!`, `include_str!`, and Go `//go:embed` edges), plus `gix` for chronological, rename-aware git co-change history.
- **Storage & graph:** Bundled `rusqlite` SQLite v3 WAL (`.codemap/index-v3.sqlite3`, `12.0 MiB` on `facebook/react`), `petgraph` weighted PageRank, and Tarjan SCC.
- **Measured Criterion 0.8.2 latencies on `facebook/react` (Apple M4 Max):**
  - Cold parallel sync (4,584 AST files, 8,380 edges): **868.3 ms** (~5,280 files/s)
  - Incremental `mtime` stat sync: **36.4 ms** (~126,000 files/s)
  - Weighted PageRank load & rank: **7.58 ms**
  - `PreToolUse` hook fast-path: **4.08 ms**
  - `PostToolUse` cycle + `.codemap.toml` `[[boundaries]]` check: **9.93 ms**
  - `CODEOWNERS` resolution across 7,280 files: **3.01 ms**

It complements — rather than replaces — your editor's LSP: use **LSP** for type errors and symbol references, **`Grep`/`Read`** for literal strings and implementation details, and **`ast-codemap`** for repo structure, blast radius, covering tests, `CODEOWNERS`, architectural boundaries, and git co-changes.

---

## 6. Try It or Reproduce Every Number Locally

```bash
# Install via Homebrew (macOS / Linux)
brew install jmclaughlin724/tap/ast-codemap

# Or install prebuilt SHA-256-verified binary (macOS / Linux — no Rust needed)
curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.sh | sh

# Or via Cargo / cargo-binstall
cargo install ast-codemap

# Activate privately in any git repo (gitignored, zero repo footprint)
codemap init --local && codemap index --full && codemap map
```

Native plugins (with automatic `SessionStart`, `PreToolUse`, and `PostToolUse` hooks) ship out of the box for **Claude Code**, **OpenAI Codex**, **Google Antigravity**, and **Nous Hermes Agent**, plus standard stdio MCP (`codemap mcp`) for **Cursor, Windsurf, Cline, and Zed**.

To reproduce the `facebook/react` benchmarks on your own machine:

```bash
git clone https://github.com/jmclaughlin724/ast-codemap.git && cd ast-codemap
cargo run --release --example agent_vs_codemap
cargo bench --bench codemap
```

- **GitHub:** https://github.com/jmclaughlin724/ast-codemap
- **Docs & Full Benchmark Tables:** https://jmclaughlin724.github.io/ast-codemap/benchmarks
