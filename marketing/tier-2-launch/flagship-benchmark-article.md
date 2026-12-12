# We Headlessly Benchmarked 4 AI Coding Agents on `facebook/react`: Why `Grep` Misses Most of the Blast Radius (and Fixing It with Rust + SQLite)

> _Every figure behind this post is on the live [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks), which reads it from the data that our open-source, reproducible harnesses (`examples/agent_vs_codemap.rs`, `scripts/bench-headless-agents.mts`, and `benches/codemap.rs`) measured on a pinned `facebook/react` commit. The [test environment](https://jmclaughlin724.github.io/ast-codemap/benchmarks#test-environment-isolation-flags-and-reproduction) names the commit and the machine._

When an AI coding agent misses a downstream caller, forgets to run the right test suite, or spends turn after turn reading files before writing a single line of code, it is tempting to blame the model.

More often, the culprit is how we make the model explore repositories.

Out of the box, **Claude Code**, **OpenAI Codex**, **Google Antigravity**, and **Nous Hermes Agent** research codebases with three primitives: `Glob` (filename guesses), `Grep` (raw regex text search), and `Read` (loading entire files into context). On a toy project, regex search looks fine. On a modern monorepo with `index.ts` re-export barrels, `tsconfig.json` path aliases, workspace `package.json` exports, `import type` edges, and `.sql` migrations, raw text search silently drops the exact dependencies that matter most.

To quantify that failure mode — and verify whether a deterministic local AST + git graph actually saves tokens and wall-clock time across real agent loops — we built [**ast-codemap**](https://github.com/jmclaughlin724/ast-codemap) (`v0.5.0`, MIT, pure Rust + SQLite) and benchmarked it head-to-head against default agent search on **`facebook/react`**.

---

## 1. The `Pipeline.ts` Failure Mode: Why `Grep` Misses Most of the Blast Radius

Consider a routine engineering task inside `facebook/react`: you are about to modify `compiler/packages/babel-plugin-react-compiler/src/Entrypoint/Pipeline.ts`, and you ask your coding agent:

> _"Determine the blast radius of editing `Entrypoint/Pipeline.ts`: (1) total count of files that depend on it directly or transitively, (2) its direct importer file paths, and (3) all test suite files covering it directly or indirectly."_

Here is what default text search sees vs. the actual resolved import graph:

| Task & Target                                        | Default Agent Baseline              | What the Baseline Misses                                                           | With `ast-codemap`                                  |
| ---------------------------------------------------- | ----------------------------------- | ---------------------------------------------------------------------------------- | --------------------------------------------------- |
| **Blast Radius** (`Pipeline.ts`)                     | Repo-wide `Grep "Pipeline"`         | Indirect and cross-package callers; it also flags files that only mention the name | Every resolved direct and transitive dependent      |
| **Covering Tests** (`Pipeline.ts`)                   | `Glob "*pipeline*test*"`            | Every real covering suite, because none of their names contain `pipeline`          | Covering test files reached through imports         |
| **Covering Tests** _(grep)_                          | `Grep "Pipeline"` in compiler tests | Suites that reach `Pipeline.ts` only through barrels or other packages             | Covering test files reached through imports         |
| **Core Architecture Hubs** (`compiler/src`)          | `Glob "*index*"` / `"*Entrypoint*"` | Hubs such as `HIR.ts`, `CompilerError.ts`, and `Environment.ts`                    | The top hubs by weighted PageRank                   |
| **Symbol Lookup** (`Environment`)                    | `Grep -n "Environment"`             | Precision: the declarations are buried among comments and call sites               | Exact AST declarations only                         |
| **Non-Code Co-Changes** (`.ts` ↔ `.sql` w/ `git mv`) | `Grep` across `.ts` files           | Coupled `.sql` files that share no code identifiers                                | Every coupled pair, from rename-aware `gix` history |

The [accuracy table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#itemized-5-task-accuracy-and-noise-breakdown) lists the measured hits, misses, false alarms, recall, and in-process time for each row.

Why does `Grep` miss most of the dependents and covering test suites?

Because real TypeScript code rarely imports internal modules directly by leaf filename. Downstream callers — including multi-hop test suites like `DisjointSet-test.ts`, `CodegenReactiveFunction-test.ts`, `Logger-test.ts`, and `parseConfigPragma-test.ts`, plus cross-package workspace consumers — import through `Entrypoint/index.ts` re-export barrels or workspace `package.json` `"exports"` without ever mentioning `"Pipeline"` in their text.

Even when a default agent tries to trace barrels manually, it hits a brick wall. In our live headless runs of **Claude Code** without `ast-codemap`, Claude searched and read files across several turns and still returned an approximate count.

With `ast-codemap` wired in, the exact same Claude Code prompt finished in fewer turns and tool calls, and used fewer tokens. The [Claude Code run table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks) lists each run's tokens, tool calls, and duration.

---

## 2. Single-Call Context Payload Compression (`tiktoken`)

Before looking at full multi-turn sessions, we measured the exact UTF-8 byte size and BPE token count (`o200k_base` and `cl100k_base`) of what gets injected into context for each task on `facebook/react`:

| Task & Target                     | Default Baseline                         | `ast-codemap` Payload            |
| --------------------------------- | ---------------------------------------- | -------------------------------- |
| **Blast Radius** (`Pipeline.ts`)  | Repo-wide `Grep` + direct reads          | `PreToolUse` hook note           |
| **Package Map** (`compiler/src`)  | Reading every source file in the package | `codemap map --focus --limit 15` |
| **Symbol Lookup** (`Environment`) | `git grep -n`                            | `codemap symbols Environment`    |

In every row, the `ast-codemap` payload is a small fraction of the default baseline's bytes and tokens. The [payload table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#1-single-call-payload-footprint-bytes--bpe-tokens) lists the exact bytes, tokens, and ratios.

---

## 3. End-to-End Headless Multi-Agent A/B Benchmarks

Payload ratios alone don't prove an agent will actually spend fewer API tokens — poorly designed MCP servers can bloat system prompts, trigger redundant tool loops, or spill giant JSON blobs to disk.

So we wrote `scripts/bench-headless-agents.mts` to execute **4 real coding agent CLIs headlessly** on two identical checkouts of `facebook/react` — one clean baseline checkout using built-in `Glob`/`Grep`/`Read` tools, and one indexed checkout wired to `ast-codemap` — capturing each harness's native API token telemetry across three tasks (Blast Radius, Package Map, Symbol Lookup).

In the stored runs, every harness used fewer total session tokens and less wall time with `ast-codemap`. The [agent table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks) lists, for each agent, its CLI version and model, the tasks it completed, total and fresh + output tokens with and without `ast-codemap`, wall time, and recall.

A few highlights from the per-task breakdown:

- **Claude Code** needed far fewer LLM turns and tool calls.
- **Google Antigravity** saw its largest token and wall-time savings on Blast Radius.
- **OpenAI Codex** also saw its largest token savings on Blast Radius.
- **Nous Hermes Agent** saw its largest token and wall-time savings on Symbol Lookup.

The per-harness tabs under the agent table show each task's uncached input, prompt-cache reads, output tokens, tool calls, duration, and recall.

---

## 4. Three Practical Systems Lessons for Anyone Building MCP & Agent Tools

Even if you never install `ast-codemap`, running live headless A/B benchmarks across 4 harnesses taught us three concrete engineering lessons that didn't show up in unit tests:

### Lesson 1: Large MCP responses trigger silent disk-spillover loops

Early in benchmarking Google Antigravity, our `impact` and `repo_map` responses were verbose enough that the harness automatically spilled tool outputs to temporary files on disk — forcing the agent to spend extra turns reading chunks of its own MCP output back in. Tightening `codemap mcp` so inline `content[0].text` stays compact and bounded by `max_chars`, with strict `focus` filtering and per-file skeleton caps, removed the spillovers and turned a marginal Blast Radius speedup into a clear token and wall-time win. The Antigravity tab on the [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks) records each run's spillovers.

### Lesson 2: Watch out for dual-channel MCP serialization (`content` + `structuredContent`)

The MCP specification allows returning both human-readable `content` and schema-validated `structuredContent`. During our OpenAI Codex `Package Map` run, fresh tokens unexpectedly _rose_ even though total turns stayed low. Inspecting the RPC payloads revealed that Codex serialized _both_ `content` and `structuredContent` into the prompt context. Bounding the default `repo_map` budget to `10,000` chars shrank the combined dual-channel RPC payload.

### Lesson 3: Real-world static graphs need `node_modules`-free resolution, barrel filtering, and `import type` separation

Three edge cases separate a demo AST parser from one that survives production monorepos:

1. **Broken `tsconfig.json` `"extends"` in fresh clones:** In a fresh checkout of `facebook/react` without `node_modules`, `babel-plugin-react-compiler/tsconfig.json` extends `@tsconfig/strictest/tsconfig.json`, which isn't installed on disk. Falling back gracefully in `oxc_resolver` preserves relative imports, barrel `index.ts` re-exports, ESM `.js` → `.ts` extension aliases, and workspace `package.json` `"exports"` without requiring `npm install`.
2. **Pure barrel symbol filtering:** If `Entrypoint/index.ts` re-exports many modules, a naive file-level graph treats every consumer of `index.ts` as depending on all of them. Filtering barrel edges by imported symbol names keeps disjoint barrel consumers out of the blast radius.
3. **Zero false cycles on type-only imports:** `facebook/react` contains many TypeScript `import type` statements. Naive cycle detectors flag those as circular dependencies. Separating load-time edges from `import type` (and skipping Python `if TYPE_CHECKING:` blocks) keeps Tarjan SCC cycle checks noise-free.

---

## 5. Under the Hood: One Local Rust Binary, Zero Cloud Bytes

`ast-codemap` is written in `#![forbid(unsafe_code)]` Rust and compiles into a single local binary (`codemap`) with no background daemon, no network calls, and no telemetry:

- **Parsers & resolvers (`rayon`-parallel):** `oxc` + `oxc_resolver` (TS/JS), `tree-sitter` (Rust, Python, Go, with `sqlx::query_file*!`, `include_str!`, and Go `//go:embed` edges to the files they load), plus `gix` for chronological, rename-aware git co-change history.
- **Storage & graph:** Bundled `rusqlite` SQLite WAL (`.codemap/index-v6.sqlite3`; the [corpus table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#corpus-anatomy-and-sqlite-footprint) lists its size on `facebook/react`), `petgraph` weighted PageRank, and Tarjan SCC.
- **Criterion 0.8.2 medians on `facebook/react`** (listed under [engine microbenchmarks](https://jmclaughlin724.github.io/ast-codemap/benchmarks#engine-microbenchmarks), with the machine named in the [test environment](https://jmclaughlin724.github.io/ast-codemap/benchmarks#test-environment-isolation-flags-and-reproduction)):
  - Cold parallel sync (`index/first_sync`)
  - Incremental `mtime` stat sync (`index/resync_unchanged`)
  - Weighted PageRank load & rank (`graph/load_and_pagerank`)
  - `PreToolUse` hook fast-path (`hooks/pre_edit_repeat`)
  - `PostToolUse` broken-import + `.codemap.toml` `[[boundaries]]` check (`hooks/post_edit_unchanged`)
  - `CODEOWNERS` resolution across every tracked file (`codeowners/owners_of_every_tracked_file`)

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

Native plugins ship out of the box for **Claude Code** (`SessionStart`, `PreToolUse`, `PostToolUse`, `FileChanged`, `SessionEnd`), **OpenAI Codex** (`SessionStart`, `PreToolUse`, `PostToolUse`, `SessionEnd`), **Google Antigravity** (`SessionStart`, `PostToolUse`, `PostInvocation`), and **Nous Hermes Agent** (portable Agent Plugins v1 MCP + skill), plus standard stdio MCP (`codemap mcp`) for **Cursor, Windsurf, Cline, and Zed** and `codemap lsp` for editor import/boundary diagnostics.

To reproduce the `facebook/react` benchmarks on your own machine:

```bash
git clone --depth 1 --branch v0.5.0 https://github.com/jmclaughlin724/ast-codemap.git && cd ast-codemap
cargo run --release --example agent_vs_codemap
cargo bench --bench codemap
```

- **GitHub:** https://github.com/jmclaughlin724/ast-codemap
- **Docs & Full Benchmark Tables:** https://jmclaughlin724.github.io/ast-codemap/benchmarks
