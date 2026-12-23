# We Headlessly Benchmarked 3 AI Coding Agents on `grafana/grafana`: Why `Grep` Misses Most of the Blast Radius (and Fixing It with Rust + SQLite)

> _Every figure behind this post is on the live [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks), which reads it from the data that our open-source, reproducible harnesses (`examples/agent_vs_codemap.rs`, [`scripts/bench-headless-agents.mts`](https://github.com/jmclaughlin724/ast-codemap/blob/v0.5.5/scripts/bench-headless-agents.mts) and [`scripts/measure-resources.mts`](https://github.com/jmclaughlin724/ast-codemap/blob/v0.5.5/scripts/measure-resources.mts) at `v0.5.5`, and `benches/codemap.rs`) measured on pinned `grafana/grafana` and `microsoft/vscode` commits. The [test environment](https://jmclaughlin724.github.io/ast-codemap/benchmarks#test-environment-isolation-flags-and-reproduction) names the commits and the machine._

When an AI coding agent misses a downstream caller, forgets to run the right test suite, or spends turn after turn reading files before writing a single line of code, it is tempting to blame the model.

More often, the culprit is how we make the model explore repositories.

Out of the box, **Claude Code**, **OpenAI Codex**, **Google Antigravity**, and **Nous Hermes Agent** research codebases with three primitives: `Glob` (filename guesses), `Grep` (raw regex text search), and `Read` (loading entire files into context). On a toy project, regex search looks fine. On a modern monorepo with `index.ts` re-export barrels, `tsconfig.json` path aliases, workspace `package.json` exports, `import type` edges, and `.sql` migrations, raw text search silently drops the exact dependencies that matter most.

To quantify that failure mode — and verify whether a deterministic local AST + git graph actually saves tokens and wall-clock time across real agent loops — we built [**ast-codemap**](https://github.com/jmclaughlin724/ast-codemap) (`v0.5.6`, MIT, pure Rust + SQLite) and benchmarked it head-to-head against default agent search on **`grafana/grafana`** (plus scaling measurements across `psf/requests`, `BurntSushi/ripgrep`, `microsoft/vscode`, and `grafana/grafana`).

---

## 1. The `FolderPath.tsx` Failure Mode: Why `Grep` Misses Most of the Blast Radius

Consider a routine engineering task inside `grafana/grafana`: you are about to modify `public/app/features/alerting/unified/gma-rule-list/rule-row/FolderPath.tsx`, and you ask your coding agent:

> _"Determine the blast radius of editing `public/app/features/alerting/unified/gma-rule-list/rule-row/FolderPath.tsx`: (1) total count of files that depend on it directly or transitively, (2) its direct importer file paths, and (3) all test suite files covering it directly or indirectly."_

Here is what default text search sees vs. the actual resolved import graph:

| Task & Target                                        | Default Agent Baseline                 | What the Baseline Misses                                                                            | With `ast-codemap`                                  |
| ---------------------------------------------------- | -------------------------------------- | --------------------------------------------------------------------------------------------------- | --------------------------------------------------- |
| **Blast Radius** (`FolderPath.tsx`)                  | Repo-wide `Grep "FolderPath"`          | Indirect and multi-hop callers; it also flags Go/provisioning files that merely share the substring | Every resolved direct and transitive dependent      |
| **Covering Tests** (`FolderPath.tsx`)                | `Glob "*folderpath*test*"`             | Nearly every real covering suite, because transitive suites don't include `folderpath` in the name  | Covering test files reached through imports         |
| **Covering Tests** _(grep)_                          | `Grep "FolderPath"` in `public/` tests | Suites that reach `FolderPath.tsx` through wrapper components, views, or route modules              | Covering test files reached through imports         |
| **Core Architecture Hubs** (`alerting/unified`)      | `Glob "*index*"` / `"*Entrypoint*"`    | Hubs such as `mocks.ts`, `utils/constants.ts`, and `utils/rules.ts`                                 | The top hubs by weighted PageRank                   |
| **Symbol Lookup** (`TemplateSrv`)                    | `Grep -n "TemplateSrv"`                | Precision: the declarations are buried among hundreds of imports, type annotations, and call sites  | Exact AST declarations only                         |
| **Non-Code Co-Changes** (`.ts` ↔ `.sql` w/ `git mv`) | `Grep` across `.ts` files              | Coupled `.sql` files that share no code identifiers                                                 | Every coupled pair, from rename-aware `gix` history |

The [accuracy table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#itemized-5-task-accuracy-and-noise-breakdown) lists the measured hits, misses, false alarms, recall, and in-process time for each row.

Why does `Grep` miss most of the dependents and covering test suites?

Because real TypeScript monorepos compose UI and services in layers. Downstream callers — including multi-hop test suites like `AlertRulesPage.test.tsx`, `RecordingRulesPage.test.tsx`, `FolderListRow.test.tsx`, and `routes.test.tsx`, plus top-level route and app entry modules — depend on `FolderPath.tsx` through intermediate components and barrels without ever mentioning `"FolderPath"` in their source text. Meanwhile, repo-wide text search pulls in dozens of unrelated Go and provisioning files that happen to contain the string `"FolderPath"`.

Even when a default agent tries to trace imports manually, it pays heavily in turns and context. In our live headless runs without `ast-codemap`, agents ran repeated grep/read cycles to walk the dependency tree.

With `ast-codemap` wired in, the exact same prompt finished in far fewer turns and tool calls, used far fewer tokens, and matched the TypeScript compiler oracle. The [headless run tables](https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks) list each run's tokens, tool calls, duration, and recall.

---

## 2. Single-Call Context Payload Compression (`tiktoken`)

Before looking at full multi-turn sessions, we measured the exact UTF-8 byte size and BPE token count (`o200k_base` and `cl100k_base`) of what gets injected into context for each task on `grafana/grafana`:

| Task & Target                        | Default Baseline                      | `ast-codemap` Payload            |
| ------------------------------------ | ------------------------------------- | -------------------------------- |
| **Blast Radius** (`FolderPath.tsx`)  | Repo-wide `Grep` + direct reads       | `PreToolUse` hook note           |
| **Package Map** (`alerting/unified`) | Reading every source file in the tree | `codemap map --focus --limit 15` |
| **Symbol Lookup** (`TemplateSrv`)    | `git grep -n`                         | `codemap symbols TemplateSrv`    |

In every row, the `ast-codemap` payload is a small fraction of the default baseline's bytes and tokens. The [payload table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#1-single-call-payload-footprint-bytes--bpe-tokens) lists the exact bytes, tokens, and ratios.

---

## 3. End-to-End Headless Multi-Agent A/B Benchmarks

Payload ratios alone don't prove an agent will actually spend fewer API tokens — poorly designed MCP servers can bloat system prompts, trigger redundant tool loops, or spill giant JSON blobs to disk.

So we wrote [`scripts/bench-headless-agents.mts`](https://github.com/jmclaughlin724/ast-codemap/blob/v0.5.5/scripts/bench-headless-agents.mts) to execute **3 real coding agent CLIs headlessly** (Claude Code, Google Antigravity, and Nous Hermes Agent; OpenAI Codex is also supported in the harness via `--only codex`) on two identical checkouts of `grafana/grafana` — one clean baseline checkout using built-in `Glob`/`Grep`/`Read` tools, and one indexed checkout wired to `ast-codemap` — capturing each harness's native API token telemetry across three tasks (Blast Radius, Package Map, Symbol Lookup).

In the stored runs, every harness used far fewer total session tokens and less wall time with `ast-codemap`. The [agent table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks) lists, for each agent, its CLI version and model, the tasks it completed, total and fresh + output tokens with and without `ast-codemap`, wall time, and recall.

A few highlights from the per-task breakdown:

- **Claude Code** dropped dramatically in LLM turns, tool calls, total tokens, and wall-clock time across all three tasks.
- **Google Antigravity** cut total tokens and wall time with zero disk spillovers while reaching complete oracle recall across all three tasks.
- **Nous Hermes Agent** saw its largest blast-radius token reduction on `FolderPath.tsx` and beat baseline on every task in tokens, speed, and oracle recall.

The per-harness tabs under the agent table show each task's uncached input, prompt-cache reads, output tokens, tool calls, duration, and recall.

---

## 4. Three Practical Systems Lessons for Anyone Building MCP & Agent Tools

Even if you never install `ast-codemap`, running live headless A/B benchmarks across real harnesses taught us three concrete engineering lessons that didn't show up in unit tests:

### Lesson 1: Large MCP responses and eager schema loading inflate tokens silently

Early in benchmarking Google Antigravity, verbose `impact` and `repo_map` responses caused the harness to spill tool outputs to temporary files on disk — forcing extra turns to read chunks of its own MCP output back in. Tightening `codemap mcp` so inline `content[0].text` stays bounded by `max_chars`, with strict `focus` filtering and per-file skeleton caps, eliminated every spillover. Similarly, in Claude Code, disabling deferred ToolSearch eagerly injected every built-in and MCP tool schema on turn 1; letting native deferred ToolSearch load schemas on demand kept turn-1 overhead minimal even with full typed `outputSchema` definitions.

### Lesson 2: Watch out for dual-channel MCP serialization and harness isolation

The MCP specification allows returning both human-readable `content` and schema-validated `structuredContent`. Clients like OpenAI Codex serialize _both_ `content` and `structuredContent` into prompt context, so bounding the default `repo_map` budget to `10,000` chars keeps dual-channel RPC payloads compact. Equally important for benchmarking: running against an isolated profile (`hermes profile create`, `--settings` MCP deny lists, symmetric skill loading) prevents unrelated global MCP servers from contaminating turn-1 prompt budgets.

### Lesson 3: Real-world static graphs need `node_modules`-free resolution, barrel filtering, and `import type` separation

Three edge cases separate a demo AST parser from one that survives production monorepos like `grafana/grafana` and `microsoft/vscode`:

1. **Resolution without `node_modules`:** In fresh clones without `npm install`, `tsconfig.json` `"extends"` chains and `"paths"` / `"baseUrl"` aliases still need to resolve cleanly. Falling back gracefully in `oxc_resolver` preserves relative imports, `tsconfig` path mappings, barrel `index.ts` re-exports, ESM `.js` → `.ts` extension aliases, and workspace `package.json` `"exports"` without requiring `node_modules`.
2. **Pure barrel symbol filtering:** If a barrel `index.ts` re-exports many modules, a naive file-level graph treats every consumer of `index.ts` as depending on all of them. Filtering barrel edges by imported symbol names keeps disjoint barrel consumers out of the blast radius.
3. **Zero false cycles on type-only imports:** Large TypeScript monorepos contain thousands of `import type` statements. Naive cycle detectors flag those as circular dependencies. Separating load-time edges from `import type` (and skipping Python `if TYPE_CHECKING:` blocks) keeps Tarjan SCC cycle checks noise-free.

---

## 5. Under the Hood: One Local Rust Binary, Zero Cloud Bytes

`ast-codemap` is written in `#![forbid(unsafe_code)]` Rust and compiles into a single local binary (`codemap`) with no background daemon, no network calls, and no telemetry:

- **Parsers & resolvers (`rayon`-parallel):** `oxc` + `oxc_resolver` (TS/JS), `tree-sitter` (Rust, Python, Go, with `sqlx::query_file*!`, `include_str!`, and Go `//go:embed` edges to the files they load), plus `gix` for chronological, rename-aware git co-change history.
- **Storage & graph:** Bundled `rusqlite` SQLite WAL (`.codemap/index-v*.sqlite3`; the [corpus table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#corpus-anatomy-and-sqlite-footprint) lists its size on `grafana/grafana` and the resource scaling table spans `psf/requests` through `microsoft/vscode` and `grafana/grafana`), `petgraph` weighted PageRank, and Tarjan SCC.
- **Criterion 0.8.2 medians on `grafana/grafana`** (listed under [engine microbenchmarks](https://jmclaughlin724.github.io/ast-codemap/benchmarks#engine-microbenchmarks), with the machine named in the [test environment](https://jmclaughlin724.github.io/ast-codemap/benchmarks#test-environment-isolation-flags-and-reproduction)):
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
# Install via Homebrew (macOS)
brew install jmclaughlin724/tap/ast-codemap

# Or via Cargo / cargo-binstall
cargo install ast-codemap

# Activate privately in any git repo (gitignored, zero repo footprint)
codemap init --local && codemap index --full && codemap map
```

Native plugins ship out of the box for **Claude Code** (16 lifecycle hook events + resident `mcp_tool`), **OpenAI Codex** (8 hook events + `apply_patch`/`Bash`/`spawn_agent`), **Google Antigravity** (5 lifecycle hook events + always-on `rules/AGENTS.md`), and **Nous Hermes Agent** (native unified Hermes v2 plugin with 8 tools, 7 hooks, 2 middleware stages, and Desktop pane/chip), plus standard stdio MCP (`codemap mcp`) for **Cursor, Windsurf, Cline, and Zed** and `codemap lsp` for editor import/boundary diagnostics.

To reproduce the `grafana/grafana` benchmarks on your own machine:

```bash
git clone --depth 1 https://github.com/jmclaughlin724/ast-codemap.git && cd ast-codemap
cargo run --release --example agent_vs_codemap
cargo bench --bench codemap
```

- **GitHub:** https://github.com/jmclaughlin724/ast-codemap
- **Docs & Full Benchmark Tables:** https://jmclaughlin724.github.io/ast-codemap/benchmarks
