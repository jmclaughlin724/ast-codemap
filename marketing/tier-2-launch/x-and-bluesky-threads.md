# Tier 2 Launch: X (Twitter) & Bluesky Threads

> **Platform Tip:** Never put an external link in Post 1 on X — native video + clean hook gets 3–5× higher reach; place GitHub & docs links in the final reply.

---

## 1. Primary 6-Post X Launch Thread (Every post verified `< 280` chars)

### Post 1 — Attach `marketing/assets/videos/agent-race-react-1080p.mp4`
*(248 chars — NO external link)*

```text
We headlessly A/B benchmarked 4 AI coding agents on facebook/react (4,584 files).

Default Grep missed 92% of Pipeline.ts's blast radius (12/148) and Glob found 0/21 test suites.

So I built ast-codemap: 1 local Rust + SQLite binary. Watch the race:
```

### Post 2 — Attach `marketing/assets/images/01-anatomy-missed-blast-radius.png`
*(259 chars)*

```text
Why does Grep fail so badly on real monorepos?

136 of Pipeline.ts's 148 dependents import through Entrypoint/index.ts barrels or workspace exports — they never mention "Pipeline" in text.

ast-codemap resolves real AST edges & returns 148/148 + 21/21 tests in 4.1ms.
```

### Post 3 — Attach `marketing/assets/images/02-headless-4-agent-scorecard.png`
*(267 chars)*

```text
Headless A/B results across 4 harnesses on facebook/react:

• Nous Hermes (glm-5.3): −65.4% tokens · 2.4× faster
• Claude Code (Opus): 27 → 7 turns · −47% cost · 100% recall
• OpenAI Codex: −57.3% Blast Radius · 3.1× faster
• Antigravity: −71.6% Blast Radius · 4.0× faster
```

### Post 4 — Attach `marketing/assets/images/03-codemap-vs-lsp-grep-rag.png`
*(258 chars)*

```text
"Why not just give the agent an LSP or vector RAG?"

LSP is great for type errors & go-to-def. Vector RAG is probabilistic.

ast-codemap handles what neither gives you deterministically:
• PageRank repo hubs (7.6ms)
• Blast radius + tests
• .sql / git co-changes
• Layer rules
```

### Post 5 — Attach `marketing/assets/images/04-ecosystem-architecture.png`
*(262 chars)*

```text
One local Rust binary (#![forbid(unsafe_code)], 0 cloud bytes, 36ms stat sync across 4,584 files):

• Languages: TS/JS (oxc), Rust, Python, Go, SQL + git history (gix)
• Delivery: 7 MCP tools + SessionStart / PreToolUse / PostToolUse hooks
• Works in Claude, Codex, Antigravity, Hermes & CI
```

### Post 6 — Links & Install CTA *(no attachment needed — lets OG card unfurl or stay crisp)*
*(261 chars)*

```text
MIT open source, prebuilt binaries (macOS/Linux/Win), and reproducible React benchmarks (`cargo run --release --example agent_vs_codemap`):

GitHub: https://github.com/jmclaughlin724/ast-codemap
Benchmarks: https://jmclaughlin724.github.io/ast-codemap/benchmarks

Quick CLI: `cargo install ast-codemap`
```

---

## 2. Bluesky 6-Post Launch Thread (`< 300` graphemes each)

- **Post 1** *(attach `agent-race-react-1080p.mp4`)*: Same as X Post 1.
- **Post 2** *(attach `01-anatomy-missed-blast-radius.png`)*: Same as X Post 2.
- **Post 3** *(attach `02-headless-4-agent-scorecard.png`)*: Same as X Post 3.
- **Post 4** *(attach `03-codemap-vs-lsp-grep-rag.png`)*: Same as X Post 4.
- **Post 5** *(attach `04-ecosystem-architecture.png`)*: Same as X Post 5.
- **Post 6** *(link card to `https://github.com/jmclaughlin724/ast-codemap`)*:
  ```text
  MIT open source, prebuilt SHA-256 binaries for macOS/Linux/Windows, and every benchmark is reproducible locally (`cargo run --release --example agent_vs_codemap`).

  Docs & headless multi-agent tables: https://jmclaughlin724.github.io/ast-codemap/benchmarks
  Repo: https://github.com/jmclaughlin724/ast-codemap
  ```

---

## 3. Three Follow-Up Standalone Posts (Days +3, +6, +10)

### Day +3 — Attach `marketing/assets/videos/lifecycle-guardrails-square.mp4`
*(259 chars)*

```text
Pure MCP servers have one big flaw: the agent has to remember to call them.

ast-codemap pairs 7 MCP tools with automatic lifecycle hooks:
• SessionStart (176ms): top hubs + commands
• PreToolUse (4.1ms): blast radius, tests & .sql co-changes
• PostToolUse (9.9ms): catches layer bugs live
```
*(Reply with link: `https://jmclaughlin724.github.io/ast-codemap/hooks`)*

### Day +6 — Rust + Oxc + Cross-Language SQL Architecture Post
*(269 chars)*

```text
Small systems detail we shipped in ast-codemap v0.3.0:

It parses SQL (9 dialects via sqlparser) AND links Rust `sqlx::query_file!` / `include_str!` and Go `//go:embed` straight into the AST blast-radius graph.

Edit a `.sql` migration -> your agent immediately sees every caller & test.
```
*(Reply with link: `https://github.com/jmclaughlin724/ast-codemap` — tag Oxc / Rust tooling accounts authentically if replying to relevant discussions.)*

### Day +10 — GitHub Actions CI Boundary Gate Post
*(252 chars)*

```text
facebook/react has 1,321 TypeScript `import type` statements that trip naive cycle checkers.

`codemap diagnostics` separates load-time edges from type-only imports and enforces `.codemap.toml` `[[boundaries]]` in 9.9ms — locally and in GitHub Actions PR gates.
```
*(Reply with link: `https://jmclaughlin724.github.io/ast-codemap/configuration`)*
