# Tier 2 Launch: LinkedIn Post & 4-Slide Carousel

## Carousel Asset Preparation

LinkedIn document carousels get 2–3× higher engagement than static link posts. You can upload the 4 portrait slides (`1080×1350`) directly as a multi-image post OR combine them into a single 4-page PDF using macOS Preview / `img2pdf` / ImageMagick:

```bash
# Optional: combine into a 4-page LinkedIn Document Carousel PDF
# (or select all 4 PNGs in macOS Preview -> Print -> Save as PDF)
python3 -c '
from PIL import Image
slides = [
  "marketing/assets/images/linkedin-slide-01-hook.png",
  "marketing/assets/images/linkedin-slide-02-react-proof.png",
  "marketing/assets/images/linkedin-slide-03-guardrails.png",
  "marketing/assets/images/linkedin-slide-04-local-rollout.png",
]
imgs = [Image.open(p).convert("RGB") for p in slides]
imgs[0].save("marketing/assets/codemap-linkedin-carousel.pdf", save_all=True, append_images=imgs[1:])
'
```

Alternatively, pair the post with `marketing/assets/videos/agent-race-react-1080p.mp4` as a native video upload.

---

## LinkedIn Post Copy (Staff/Principal Engineers & Engineering Managers)

```text
Most teams adopting AI coding agents assume token burn and broken PRs are a model quality problem.

Often, it's a search problem.

By default, Claude Code, Codex, Antigravity, and other coding agents navigate repositories with `Glob`, `Grep`, and full-file `Read`. Text search breaks down fast on real monorepos where imports pass through `index.ts` barrels, workspace aliases, and database migrations.

We measured this directly on `facebook/react` (4,584 source files):
• Editing `Entrypoint/Pipeline.ts`: `Grep` found 12 of 148 real dependents (8.1%) + 27 false alarms.
• `Glob` found 0 of 21 covering test suites.
• Filename heuristics found 2 of 10 core compiler hubs.

So I built `ast-codemap` (MIT open source) — a single local Rust + SQLite binary (`codemap`) that builds a deterministic AST import graph, `CODEOWNERS` map, and rename-aware git co-change history on your laptop in under a second (~36 ms incremental sync, zero cloud bytes, zero telemetry).

We headlessly A/B benchmarked 4 coding agents on `facebook/react`:
→ Claude Code (Opus 5.5): 27 → 7 turns · −43.3% tokens · −47% API cost · 54% → 100% recall
→ Google Antigravity: −42.5% total tokens (−71.6% & 4.0× faster on Blast Radius) · 60% → 100% recall
→ OpenAI Codex: −43.2% total tokens (−57.3% on Blast Radius) · 2.7× faster
→ Nous Hermes (glm-5.3): −65.4% total tokens · 2.4× faster

What matters most for engineering teams:
1. Push, not just pull: `PreToolUse` hooks (4.1 ms) warn agents of blast radius, covering tests, `CODEOWNERS`, and historically coupled `.sql`/config files *before* they edit.
2. Live architectural gates: `PostToolUse` (9.9 ms) and GitHub Actions CI (`codemap diagnostics`) catch load-time import cycles and `.codemap.toml` `[[boundaries]]` violations while ignoring TypeScript's `import type` edges (1,321 in React).
3. Enterprise-safe by design: 100% local, zero cloud indexing, `#![forbid(unsafe_code)]`, SHA-256-verified binaries for macOS, Linux, and Windows.

Swipe through the 4 slides for the benchmark breakdown — repo & full reproducible harness link in the first comment.

#SoftwareEngineering #AIAgents #DeveloperTools #RustLang #Monorepo #OpenSource
```

### First Comment (Post immediately after publishing)

```text
GitHub (MIT, prebuilt binaries + copy-paste AI agent setup prompts):
https://github.com/jmclaughlin724/ast-codemap

Install CLI:
`brew install jmclaughlin724/tap/ast-codemap`  |  `cargo install ast-codemap`

Full interactive benchmarks & CLI isolation methodology:
https://jmclaughlin724.github.io/ast-codemap/benchmarks

Reproduce the 5-task accuracy benchmark locally:
`cargo run --release --example agent_vs_codemap`
```
