# Shareable Video, GIF, Shorts & Recurring Content Playbook (`v0.3.1`)

Every shareable video, looping GIF, bookmark-worthy terminal shot, Repo X-Ray Receipt, and interactive demo in `marketing/assets/` — mapped to its highest-converting channels, ready-to-paste captions, voiceover scripts, and recurring weekly workflow.

---

## 1. Complete Asset-to-Channel Matrix

| Asset (`marketing/assets/`)                                                           | Dimensions / Format                    | Primary Platforms                                                    | Core Viral Hook                                                                                                            |
| ------------------------------------------------------------------------------------- | -------------------------------------- | -------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| `videos/agent-race-react-1080p.mp4`                                                   | `1920×1080` MP4 (23.8s)                | X, Bluesky, Reddit (`r/ClaudeCode`), LinkedIn, YouTube               | Split-screen race: Claude Code `16.9s / 100% recall / $0.13` vs `35.7s / 43% recall / $0.22`                               |
| `gifs/agent-race-react.gif`                                                           | `1040px` looping GIF                   | GitHub PRs, Discord `#showcase`, Slack, Dev.to, Hashnode             | Zero-click auto-looping race right inside Markdown & chat                                                                  |
| `videos/lifecycle-guardrails-square.mp4` + `gifs/lifecycle-guardrails-square.gif`     | `1080×1080` MP4 (18s) + `760px` GIF    | X mobile feed, LinkedIn, Reddit, Claude Discord                      | Push > Pull: `SessionStart` → `PreToolUse` (`4.1 ms`) → `PostToolUse` (`9.9 ms`) catches & auto-fixes boundary violation   |
| `videos/zero-touch-install-1080p.mp4` + `gifs/zero-touch-install.gif`                 | `1920×1080` MP4 (15.5s) + `1040px` GIF | X reply #2, Quickstart embeds, Cursor/Zed forums                     | Eliminates setup friction: 1-line install → `4,584` files indexed in `868 ms` → PageRank hubs                              |
| `videos/four-agent-battle-royale-1080p.mp4` + `gifs/four-agent-battle-royale.gif`     | `1920×1080` MP4 (18.5s) + `1040px` GIF | X, `r/AI_Agents`, `r/ChatGPTCoding`, Nous/Codex/Antigravity Discords | All 4 harnesses race simultaneously (`-42.5%` to `-65.4%` tokens, `1.8×–2.7×` faster)                                      |
| `videos/polyglot-sql-cochange-1080p.mp4` + `gifs/polyglot-sql-cochange.gif`           | `1920×1080` MP4 (17s) + `1040px` GIF   | `r/rust`, `r/golang`, `r/PostgreSQL`, X backend dev crowd            | Edit `.sql` migration → `Grep` finds `0`; `ast-codemap` catches `sqlx::query_file!`, `//go:embed` & `gix` `88%` co-changes |
| `videos/pagerank-context-crush-square.mp4` + `gifs/pagerank-context-crush-square.gif` | `1080×1080` MP4 (16s) + `760px` GIF    | `r/LocalLLaMA`, Cursor forum, X, LinkedIn                            | `378,667` tokens (`1.68 MB`) crushed to `2,436` tokens (`9.4 KB`, **155.4× smaller**) in `7.6 ms`                          |
| `videos/vertical-short-grep-lie-9x16.mp4`                                             | `1080×1920` MP4 (19s)                  | **YouTube Shorts, Instagram Reels, TikTok, X Vertical**              | _"Your AI coding agent isn't dumb — Grep is lying to it."_ (`12/148` vs `148/148`)                                         |
| `videos/vertical-short-155x-context-9x16.mp4`                                         | `1080×1920` MP4 (17s)                  | **YouTube Shorts, Instagram Reels, TikTok, X Vertical**              | _"Fit a 131-file compiler into 2,436 tokens — 100% locally in Rust."_                                                      |
| `images/05-terminal-shot-pretooluse-hook.png`                                         | `1600×900` PNG                         | X, Bluesky, LinkedIn (high-bookmark code shot)                       | Exact `455`-token `PreToolUse` hook output before editing `Pipeline.ts`                                                    |
| `images/06-terminal-shot-sql-cross-lang.png`                                          | `1600×900` PNG                         | X, `r/rust`, `r/golang`, Postgres channels                           | Split Rust `sqlx` + Go `//go:embed` + `codemap impact` output                                                              |
| `images/07-terminal-shot-boundaries-toml.png`                                         | `1600×900` PNG                         | X, LinkedIn, DevOps / Platform Eng groups                            | `.codemap.toml` `[[boundaries]]` + `9.9 ms` violation catch (`0` false cycles on `1,321` `import type`)                    |
| `images/08-team-token-roi-calculator.png`                                             | `1600×900` PNG                         | LinkedIn, Engineering Manager Slack/Discord                          | Scaled team token, wait-time, and Opus API savings (`10` devs = `111M` tok & `26 hrs/mo` saved)                            |
| `receipts/xray-receipt-{facebook-react,ast-codemap}.{png,txt}`                        | `1200×675` PNG + ASCII                 | X, HN replies, Reddit, OSS Maintainer threads                        | Shareable diagnostic "X-Ray Receipt" for any git repo (`npm run marketing:receipt`)                                        |
| `interactive/codemap-interactive-demo.html`                                           | Standalone HTML                        | Blog `<iframe>`, portfolio, Loom walkthroughs                        | Live A/B race replay + 4-agent explorer + interactive Team ROI Calculator with 1-click share                               |

---

## 2. Ready-to-Post Short-Form Video Captions (All `< 280` chars for X / Bluesky)

### A. `zero-touch-install-1080p.mp4`

```text
No daemon. No cloud upload. No Rust toolchain required.

1-line install -> `codemap init --local` -> indexes 4,584 files in facebook/react (8,380 AST edges) in 868 ms and ranks the top PageRank hubs in 7.6 ms:
```

_(Reply with: `brew install jmclaughlin724/tap/ast-codemap` or `curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.sh | sh` + repo link)_

### B. `four-agent-battle-royale-1080p.mp4`

```text
We raced 4 AI coding agents simultaneously on facebook/react (4,584 files) — default Glob/Grep vs. ast-codemap:

• Hermes (glm-5.3): −65.4% tok · 2.4× faster
• Claude Code (Opus): −43.3% · 27→7 turns
• Codex: −43.2% · 2.7× faster
• Antigravity: −42.5% · 0 spills

Watch all 4:
```

### C. `polyglot-sql-cochange-1080p.mp4`

```text
The silent production bug Grep can never catch:

You edit `db/002_active_users.sql`. Grep finds 0 code callers.

ast-codemap v0.3.1 links Rust `sqlx::query_file!`, `include_str!`, Go `//go:embed`, AND rename-aware git co-changes into one local blast-radius graph:
```

### D. `pagerank-context-crush-square.mp4`

```text
Reading 131 files in React Compiler burns 378,667 tokens (1.68 MB).
Filename Glob (*index*) misses 8 of the 10 real hubs.

`codemap map --focus` runs weighted PageRank in 7.6 ms and delivers all 10/10 hubs in 2,436 tokens (155.4× smaller):
```

### E. `vertical-short-grep-lie-9x16.mp4` (YouTube Shorts / Reels / TikTok)

- **Title:** `Why Grep misses 92% of blast radius in AI coding agents (fixed in 4ms)`
- **Description / Tags:** `Tested on facebook/react (4,584 files). ast-codemap is an MIT local Rust + SQLite AST graph for Claude Code, OpenAI Codex, Antigravity, Hermes, Cursor, and Zed. Repo: https://github.com/jmclaughlin724/ast-codemap #coding #ai #claudecode #rustlang #devtools #programming`

### F. `vertical-short-155x-context-9x16.mp4` (YouTube Shorts / Reels / TikTok)

- **Title:** `Fit a 131-file compiler into 2,436 tokens (155× smaller context for AI agents)`
- **Description / Tags:** `Weighted PageRank + AST body stripping in 7.6 ms, 100% locally with 0 cloud bytes. Cuts total session tokens 42.5%–65.4% across Claude Code, Codex, Antigravity, and Hermes. https://github.com/jmclaughlin724/ast-codemap #aiagents #localllm #rust #softwareengineering #mcp`

---

## 3. Optional 20-Second Founder Voiceover Scripts (For Shorts / Reels / Loom)

Adding a crisp 18–20 second human voiceover track to the vertical MP4s (`ffmpeg -i video.mp4 -i voice.m4a -c:v copy -c:a aac -shortest out_vo.mp4`) lifts Shorts/Reels retention dramatically.

### Voiceover A — Timed to `vertical-short-grep-lie-9x16.mp4` (19s)

- **[0–3.5s]** _"Your AI coding agent isn't dumb — `Grep` is lying to it."_
- **[3.5–9s]** _"We tested default `Grep` on `facebook/react`. When editing `Pipeline.ts`, `Grep` only found 12 of 148 dependents and `Glob` found zero of 21 test suites, because 136 callers hide behind `index.ts` barrels."_
- **[9–15.5s]** _"So I built `ast-codemap` — a local Rust and SQLite AST graph. In 4 milliseconds and 455 tokens, it hands Claude Code all 148 callers and 21 tests — cutting Opus time in half and cost by 47%."_
- **[15.5–19s]** _"100% local, zero cloud bytes, MIT open source. Grab it on GitHub."_

### Voiceover B — Timed to `vertical-short-155x-context-9x16.mp4` (17s)

- **[0–3.5s]** _"Stop stuffing 378,000 tokens of raw code into your coding agent."_
- **[3.5–9.5s]** _"`ast-codemap` parses your repo into a local SQLite graph in Rust, runs weighted PageRank in 7.6 milliseconds, and strips function bodies down to 2,436 tokens — 155 times smaller with 10 out of 10 core hubs."_
- **[9.5–14s]** _"Across four coding agents on React, it cut total tokens 43 to 65 percent."_
- **[14–17s]** _"One command install, zero cloud uploads. Link in bio."_

---

## 4. Recurring Viral Series: "OSS Monorepo X-Ray of the Week"

Turn `ast-codemap` from a one-day launch spike into a repeatable weekly developer series using [`scripts/repo-receipt.mts`](../../scripts/repo-receipt.mts):

### How to Generate a Fresh X-Ray Receipt in 60 Seconds

```bash
# 1. Clone any popular TypeScript, Rust, Python, Go, or SQL repository
git clone --depth=200 https://github.com/astral-sh/ruff.git /tmp/xray-ruff

# 2. Initialize locally (zero repo footprint) & generate both ASCII + 1200×675 PNG receipt
(cd /tmp/xray-ruff && codemap init --local && codemap index --full)
npm run marketing:receipt -- /tmp/xray-ruff
```

This writes `marketing/assets/receipts/xray-receipt-xray-ruff.{png,txt}` automatically.

### 5 High-Engagement Target Repos for Weeks 1–5

1. **Week 1:** `facebook/react` _(already pre-generated: `marketing/assets/receipts/xray-receipt-facebook-react.{png,txt}`)_
2. **Week 2:** `astral-sh/ruff` (Rust monorepo — huge `r/rust` + Python crossover engagement)
3. **Week 3:** `vercel/next.js` (TypeScript + Rust turbo monorepo — massive barrel & workspace graph)
4. **Week 4:** `supabase/supabase` (TypeScript + PostgreSQL `.sql` migrations — showcases v0.3 SQL + co-change edges)
5. **Week 5:** `denoland/deno` (Rust + TypeScript hybrid — showcases polyglot indexing)

### Weekly Post Template (Attach `xray-receipt-<repo>.png`)

```text
Monorepo X-Ray #<N>: <owner>/<repo> scanned 100% locally in <cold_ms> ms with ast-codemap.

• Top architectural hub: `<#1 hub>` (<importers> direct importers · <reach> transitive reach)
• Highest blast-radius file: `<hotspot>` (<deps> dependents · <tests> covering tests)
• Most surprising git co-change pair: `<a>` <-> `<b>` (<degree>%)

Reply with your favorite open-source repo and I'll X-Ray it next — or run `codemap init --local && codemap map` on your own repo: https://github.com/jmclaughlin724/ast-codemap
```
