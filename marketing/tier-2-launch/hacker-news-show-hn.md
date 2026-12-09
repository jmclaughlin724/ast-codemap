# Tier 2 Launch: Hacker News (`Show HN`)

## Posting Checklist

- **Best Window:** Tuesday–Thursday, 8:30–10:00 AM ET
- **Target URL:** `https://github.com/jmclaughlin724/ast-codemap` _(or your live hosted version of `flagship-benchmark-article.md`)_
- **Rule of Thumb:** Stay online for the first 4–6 hours to answer technical questions concisely and without defensiveness.

---

## Title Options (All `< 80` chars, factual, zero hype)

1. **(Recommended — 79 chars):**
   `Show HN: ast-codemap – Local Rust AST, blast-radius & co-change map for agents`
2. **(79 chars):**
   `Show HN: ast-codemap – Local Rust + SQLite repo graph so AI agents stop grepping`
3. **(79 chars):**
   `Show HN: ast-codemap – Deterministic AST import & test map for AI coding agents`

---

## Author's First Comment (Post Immediately After Submitting)

```text
Hi HN — I built ast-codemap (MIT, Rust + bundled SQLite v3, `codemap` CLI) after watching Claude Code, Codex, and other coding agents burn 10–25 turns grepping around medium-to-large repos and still missing most downstream callers and tests.

The concrete failure mode that motivated it: take `Entrypoint/Pipeline.ts` inside `facebook/react` (4,584 AST files). If an agent runs `Grep "Pipeline"`, it gets 40 text matches — 27 are docs, comments, or unrelated packages, and it finds 12 of 148 actual dependents (8.1%). The other 136 callers import through `Entrypoint/index.ts` barrels or workspace package exports without ever mentioning `"Pipeline"` in their source text. Similarly, `Glob "*pipeline*test*"` matches 2 compiler error fixtures and 0 of the 21 covering test suites.

What ast-codemap does instead:
- Parses TypeScript/JS (`oxc` + `oxc_resolver`), Rust, Python, Go (`tree-sitter`), and SQL (`sqlparser`, 9 dialects) plus `CODEOWNERS` and rename-aware `.git` history (`gix`) into a local `.codemap/index-v3.sqlite3` file. Zero cloud calls, zero background daemon, `#![forbid(unsafe_code)]`.
- Cold parallel index on `facebook/react` takes ~868 ms on M4 Max; subsequent `stat`-based incremental resyncs take ~36 ms across 4,584 files.
- Delivers context both via 7 read-only stdio MCP tools (`repo_map`, `file_context`, `impact`, `symbol_search`, `ownership`, `diagnostics`, `project_info`) and automatic lifecycle hooks (`SessionStart`, `PreToolUse` in ~4 ms, `PostToolUse` in ~10 ms) for Claude Code, OpenAI Codex, Google Antigravity, and Nous Hermes Agent — plus any MCP client (Cursor, Windsurf, Zed) and CI.

We also wrote a reproducible headless A/B harness (`scripts/bench-headless-agents.mts`) that runs 4 coding agent CLIs against pinned `facebook/react` (`edae846a9a`) with and without ast-codemap:
- Claude Code (`claude-opus-5-5`): 27 → 7 turns, −43.3% total tokens, −47% cost ($0.56 → $0.30), 2.6× faster, recall 54.3% → 100%.
- Google Antigravity (`gemini-4-neon-high`): −42.5% total tokens (−71.6% / 4.0× faster on Blast Radius after eliminating 3 → 0 disk spillovers), recall 60% → 100%.
- Nous Hermes (`glm-5.3`): −65.4% total tokens, 2.4× faster.
- OpenAI Codex: −43.2% total tokens (−57.3% on Blast Radius), 2.7× faster.

Two unexpected engineering findings while benchmarking MCP wire behavior:
1. Large MCP JSON responses cause some harnesses (Antigravity) to spill tool outputs to temp files and burn extra turns reading them back; keeping inline text under ~9.5k chars fixed all spillovers.
2. OpenAI Codex serializes both `content` and `structuredContent` into model context, doubling wire tokens if you don't budget both.

You can reproduce the 5-task accuracy & payload benchmark on your own machine with `cargo run --release --example agent_vs_codemap` (auto-fetches the pinned React commit), or try it locally on any repo via `brew install jmclaughlin724/tap/ast-codemap` / `cargo install ast-codemap` and `codemap init --local` (gitignored, zero repo footprint).

Docs & full benchmark tables: https://jmclaughlin724.github.io/ast-codemap/benchmarks

Happy to answer questions about the parser/resolver tradeoffs, barrel symbol filtering, or why we built this alongside LSP rather than replacing it.
```

---

## Pre-Written Responses for Top 6 HN Technical Questions

### Q1: "Why not just give the agent an LSP server?"

> They solve complementary layers. An LSP is authoritative for compiler type errors, exact symbol go-to-definition, and semantic references — and ast-codemap's skill explicitly instructs the agent to use LSP for those. What LSP doesn't give you cleanly (especially across polyglot repos without running 5 background language servers) is: (1) a PageRank-ranked repository overview with stripped declaration skeletons, (2) transitive multi-hop test suite discovery + `CODEOWNERS` in a 4 ms pre-edit hook, (3) rename-aware git co-change coupling linking `.ts`/`.rs`/`.go` to `.sql` migrations and configs, and (4) CI-enforceable `.codemap.toml` `[[boundaries]]` rules in a single static binary.

### Q2: "How does this differ from Aider's tree-sitter repo map?"

> Aider pioneered the PageRank + stripped-skeleton repo map idea, and `codemap map` builds directly on that intuition. The main differences are: (1) real module resolution (`oxc_resolver` for `tsconfig` paths, ESM `.js`→`.ts` aliases, `package.json` `"exports"`/`#imports`, and pure barrel `index.ts` symbol filtering — even with no `node_modules`), rather than identifier-name co-occurrence; (2) persistent incremental SQLite v3 graph (~36 ms stat sync on React); (3) automatic `PreToolUse` / `PostToolUse` lifecycle hooks and 7 read-only MCP tools; (4) `CODEOWNERS`, rename-aware `gix` co-changes, load-time vs. `import type` cycle separation, and native SQL + `sqlx`/`//go:embed` cross-language edges.

### Q3: "What about dynamic imports, reflection, or metaprogramming?"

> Static AST resolution can't see arbitrary runtime string concatenation or reflection — we're explicit about that. Two things help in practice: (1) `ast-codemap` also tracks git co-change coupling chronologically via `gix` (preserving history across `git mv`), so files that historically change together without a static import (migrations, DI registries, `.proto`, feature-flag configs) still surface automatically in `file_context` and `PreToolUse`; and (2) `diagnostics` reports any unresolved internal imports and unparsed files (with explicit reasons like `flow` or `templated sql`) instead of silently pretending coverage is 100%.

### Q4: "Why not embeddings / vector RAG / Sourcegraph?"

> Embeddings are probabilistic — if you're refactoring `Pipeline.ts` and need _all_ 21 test suites and _all_ 148 dependents, top-K cosine similarity will reliably drop edge-case callers, and many teams can't upload proprietary repositories to a cloud RAG index. `ast-codemap` is deterministic, runs 100% locally (`0` cloud bytes), has no background daemon or GPU requirement, and fits `facebook/react`'s entire index in a 12 MiB SQLite file.

### Q5: "Does indexing slow down every edit in huge monorepos?"

> On `facebook/react` (4,584 AST / 7,164 tracked files), cold sync is 868 ms, unchanged `stat` resync is 36.4 ms (~126,000 files/s), a single edited file re-indexes in ~10 ms, repeat `PreToolUse` hooks short-circuit via `hook_seen` in 4.1 ms, and `PostToolUse` incremental cycle + boundary checks take 9.9 ms. Hooks also stay completely silent (zero disk/token overhead) in any repository without `.codemap.toml` or `.codemap/config.toml`.

### Q6: "Why does `ast-codemap` separate `import type` in cycle detection?"

> `facebook/react` has 1,321 TypeScript `import type` statements. Naive graph checkers flag type-only cross-references as circular dependencies, drowning real runtime cycles in false positives. `oxc` lets us tag type-only edges cleanly (and similarly skip Python `if TYPE_CHECKING:` blocks), so Tarjan SCC checks only load-time edges.
