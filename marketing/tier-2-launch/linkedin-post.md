# Tier 2 Launch: LinkedIn Post & 4-Slide Carousel

## Carousel Asset Preparation

LinkedIn document carousels get higher engagement than static link posts. `npm run marketing:assets` generates the 4 portrait slides (`1080×1350`) AND packages them directly into `marketing/assets/codemap-linkedin-carousel.pdf` (hashed in `marketing/assets/manifest.json`):

```bash
npm run marketing:assets
# Writes marketing/assets/images/linkedin-slide-0{1..4}-*.png
# and marketing/assets/codemap-linkedin-carousel.pdf
```

Alternatively, pair the post with `marketing/assets/videos/agent-race-react-1080p.mp4` as a native video upload.

---

## LinkedIn Post Copy (Staff/Principal Engineers & Engineering Managers)

```text
Most teams adopting AI coding agents assume token burn and broken PRs are a model quality problem.

Often, it's a search problem.

By default, Claude Code, Codex, Antigravity, and other coding agents navigate repositories with `Glob`, `Grep`, and full-file `Read`. Text search breaks down fast on real monorepos where imports pass through `index.ts` barrels, workspace aliases, and database migrations.

We measured this directly on `facebook/react`:
• Editing `Entrypoint/Pipeline.ts`: `Grep` found only a small share of the real dependents, plus false alarms.
• `Glob` found none of the covering test suites.
• Filename heuristics found only a few of the core compiler hubs.

So I built `ast-codemap` (MIT open source) — a single local Rust + SQLite binary (`codemap`) that builds a deterministic AST import graph, `CODEOWNERS` map, and rename-aware git co-change history on your laptop (fast incremental sync, zero cloud bytes, zero telemetry).

We headlessly A/B benchmarked 4 coding agents on `facebook/react`:
→ Claude Code (Opus): far fewer turns · fewer tokens
→ Google Antigravity: fewer total tokens (the largest cut on Blast Radius)
→ OpenAI Codex: fewer total tokens (the largest cut on Blast Radius) · faster
→ Nous Hermes: far fewer total tokens · faster

What matters most for engineering teams:
1. Push, not just pull: `PreToolUse` hooks warn agents of blast radius, covering tests, `CODEOWNERS`, and historically coupled `.sql`/config files *before* they edit.
2. Live architectural gates: `PostToolUse` and `codemap lsp` catch newly introduced broken imports and `.codemap.toml` `[[boundaries]]` violations right on edit/save, while GitHub Actions CI (`codemap diagnostics`) enforces zero load-time import cycles (ignoring TypeScript's `import type` edges), broken imports, and boundary violations.
3. Enterprise-safe by design: fully local, zero cloud indexing, `#![forbid(unsafe_code)]`, SHA-256-verified binaries for macOS, Linux, and Windows.

Swipe through the 4 slides for the benchmark breakdown — repo & full reproducible harness link in the first comment.

#SoftwareEngineering #AIAgents #DeveloperTools #RustLang #Monorepo #OpenSource
```

### First Comment (Post immediately after publishing)

```text
GitHub (MIT, prebuilt binaries + copy-paste AI agent setup prompts):
https://github.com/jmclaughlin724/ast-codemap

Install CLI:
`brew install jmclaughlin724/tap/ast-codemap`  |  `cargo install ast-codemap`

Every benchmark figure, interactive tables & CLI isolation methodology:
https://jmclaughlin724.github.io/ast-codemap/benchmarks

Reproduce the 5-task accuracy benchmark locally:
`cargo run --release --example agent_vs_codemap`
```
