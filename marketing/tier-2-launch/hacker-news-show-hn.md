# Tier 2 Launch: Hacker News (`Show HN`)

## Posting Checklist

- **Best Window:** Tuesday–Thursday, 8:30–10:00 AM ET
- **Target URL:** `https://github.com/jmclaughlin724/ast-codemap` _(or your live hosted version of `flagship-benchmark-article.md`)_
- **Rule of Thumb:** Stay online for the first 4–6 hours to answer technical questions concisely and without defensiveness.

---

## Title Options (All `< 80` chars, factual, zero hype)

1. **(Recommended — 78 chars):**
   `Show HN: ast-codemap – Local Rust AST, blast-radius & co-change map for agents`
2. **(78 chars):**
   `Show HN: ast-codemap – Local Rust+SQLite repo graph so AI agents stop grepping`
3. **(79 chars):**
   `Show HN: ast-codemap – Deterministic AST import & test map for AI coding agents`

---

## Author's First Comment (Post Immediately After Submitting)

```text
Hi HN — I built ast-codemap (MIT, Rust + bundled SQLite WAL, `codemap` CLI) after watching Claude Code, Codex, and other coding agents burn turn after turn grepping around medium-to-large repos and still missing most downstream callers and tests.

The concrete failure mode that motivated it: take `public/app/features/alerting/unified/gma-rule-list/rule-row/FolderPath.tsx` inside `grafana/grafana`. If an agent runs `Grep "FolderPath"`, most of the text matches are unrelated Go/provisioning files, and it misses most of the actual TypeScript dependents because downstream views, pages, and routes import through intermediate components and barrels without ever mentioning `"FolderPath"`. Similarly, `Glob "*folderpath*test*"` misses almost every covering Jest suite.

What ast-codemap does instead:
- Parses TypeScript/JS (`oxc` + `oxc_resolver`), Rust, Python, and Go (`tree-sitter`) plus `CODEOWNERS` and rename-aware `.git` history (`gix`) for every tracked file into a local `.codemap/index-v*.sqlite3` file. Zero cloud calls, zero background daemon, `#![forbid(unsafe_code)]`.
- Indexes `grafana/grafana` (18,472 source files) and `microsoft/vscode` (17,365 source files) in one cold parallel pass; after that, a `stat`-based incremental resync skips every file whose `mtime` and size are unchanged.
- Delivers context via 9 read-only stdio MCP tools (`repo_map`, `file_context`, `impact`, `symbol_search`, `ownership`, `diagnostics`, `project_info`, `check_edits`, `hook_evaluate`), a diagnostics LSP (`codemap lsp`), and automatic fail-closed lifecycle hooks for Claude Code (16 events + resident `mcp_tool`), OpenAI Codex (8 events), Google Antigravity (5 events + always-on `rules/AGENTS.md`), and Nous Hermes Agent (native unified Hermes v2 plugin with 8 tools, 7 hooks, 2 middleware stages, and Desktop pane/chip) — plus standard stdio MCP for Cursor, Windsurf, Zed, and CI.

We also wrote a reproducible headless A/B harness (https://github.com/jmclaughlin724/ast-codemap/blob/v0.5.5/scripts/bench-headless-agents.mts) that runs coding agent CLIs against a pinned `grafana/grafana` commit with and without ast-codemap (OpenAI Codex is also supported via `--only codex`):
- Claude Code: far fewer turns, fewer total tokens, and much faster.
- Google Antigravity: fewer total tokens, faster, zero disk spillovers, and complete oracle recall.
- Nous Hermes: far fewer total tokens, faster, and higher oracle recall.

Every figure, per agent and per task, with each CLI version and model: https://jmclaughlin724.github.io/ast-codemap/benchmarks#2-end-to-end-headless-multi-agent-session-benchmarks

Two unexpected engineering findings while benchmarking MCP wire behavior:
1. Large MCP JSON responses cause some harnesses (Antigravity) to spill tool outputs to temp files and burn extra turns reading them back; bounding inline text with `max_chars` fixed all spillovers.
2. Eagerly disabling deferred ToolSearch in Claude Code or leaking unrelated global MCP servers in Hermes bloats turn-1 context before the agent makes a single call; symmetric deferred tool discovery and isolated profiles keep overhead minimal.

You can reproduce the 5-task accuracy & payload benchmark on your own machine with `cargo run --release --example agent_vs_codemap` (auto-fetches the pinned Grafana commit), or try it locally on any repo via `brew install jmclaughlin724/tap/ast-codemap` / `cargo install ast-codemap` and `codemap init --local` (gitignored, zero repo footprint).

Docs & full benchmark tables: https://jmclaughlin724.github.io/ast-codemap/benchmarks

Happy to answer questions about the parser/resolver tradeoffs, barrel symbol filtering, or why we built this alongside LSP rather than replacing it.
```

---

## Pre-Written Responses for Top 6 HN Technical Questions

### Q1: "Why not just give the agent an LSP server?"

> They solve complementary layers. An LSP is authoritative for compiler type errors, exact symbol go-to-definition, and semantic references — and ast-codemap's skill explicitly instructs the agent to use LSP for those. What LSP doesn't give you cleanly (especially across polyglot repos without running several background language servers) is: (1) a PageRank-ranked repository overview with stripped declaration skeletons, (2) transitive multi-hop test suite discovery + `CODEOWNERS` in a fast pre-edit hook, (3) rename-aware git co-change coupling linking `.ts`/`.rs`/`.go` to `.sql` migrations and configs, and (4) CI-enforceable `.codemap.toml` `[[boundaries]]` rules in a single static binary.

### Q2: "How does this differ from Aider's tree-sitter repo map?"

> Aider pioneered the PageRank + stripped-skeleton repo map idea, and `codemap map` builds directly on that intuition. The main differences are: (1) real module resolution (`oxc_resolver` for `tsconfig` paths, ESM `.js`→`.ts` aliases, `package.json` `"exports"`/`#imports`, and pure barrel `index.ts` symbol filtering — even with no `node_modules`), rather than identifier-name co-occurrence; (2) persistent incremental SQLite WAL graph (`index-v*.sqlite3`, fast `stat` sync on Grafana and VS Code); (3) automatic fail-closed lifecycle hooks, `codemap lsp`, and 9 read-only MCP tools; (4) `CODEOWNERS`, rename-aware `gix` co-changes, load-time vs. `import type` cycle separation, and `sqlx`/`include_str!`/`//go:embed` cross-language edges linking code to `.sql` and embedded assets.

### Q3: "What about dynamic imports, reflection, or metaprogramming?"

> Static AST resolution can't see arbitrary runtime string concatenation or reflection — we're explicit about that. Two things help in practice: (1) `ast-codemap` also tracks git co-change coupling chronologically via `gix` (preserving history across `git mv`), so files that historically change together without a static import (migrations, DI registries, `.proto`, feature-flag configs) still surface automatically in `file_context` and `PreToolUse`; and (2) `diagnostics` reports any unresolved internal imports, recovered `parse_errors`, and unparsed files (with explicit reasons like `flow`) instead of silently pretending coverage is complete.

### Q4: "Why not embeddings / vector RAG / Sourcegraph?"

> Embeddings are probabilistic — if you're refactoring `FolderPath.tsx` and need _all_ covering test suites and _all_ dependents, top-K cosine similarity will reliably drop edge-case callers, and many teams can't upload proprietary repositories to a cloud RAG index. `ast-codemap` is deterministic, runs fully locally (zero cloud bytes), has no background daemon or GPU requirement, and fits `grafana/grafana`'s entire index in one local SQLite file (size in the corpus table: https://jmclaughlin724.github.io/ast-codemap/benchmarks#corpus-anatomy-and-sqlite-footprint).

### Q5: "Does indexing slow down every edit in huge monorepos?"

> No. A single edited file re-indexes alone, a `stat` resync of an unchanged tree re-parses no file, repeat `PreToolUse` hooks short-circuit via `hook_seen`, and `PostToolUse` runs an incremental broken-import + boundary check (with full load-time cycle checks in `codemap diagnostics`). The Criterion medians for each of these on `grafana/grafana` (and scaling numbers through `microsoft/vscode`) are in the engine microbenchmarks: https://jmclaughlin724.github.io/ast-codemap/benchmarks#engine-microbenchmarks. Hooks also stay completely silent (zero disk/token overhead) in any repository without `.codemap.toml` or `.codemap/config.toml`.

### Q6: "Why does `ast-codemap` separate `import type` in cycle detection?"

> Large TypeScript monorepos like `grafana/grafana` and `microsoft/vscode` contain thousands of `import type` statements. Naive graph checkers flag type-only cross-references as circular dependencies, drowning real runtime cycles in false positives. `oxc` lets us tag type-only edges cleanly (and similarly skip Python `if TYPE_CHECKING:` blocks), so Tarjan SCC checks only load-time edges.
