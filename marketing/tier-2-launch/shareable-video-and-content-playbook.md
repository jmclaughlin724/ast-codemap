# Shareable Video, GIF, Shorts & Recurring Content Playbook (`v0.5.6`)

Every shareable video, looping GIF, bookmark-worthy terminal shot, Repo X-Ray Receipt, and carousel PDF in `marketing/assets/` — mapped to its highest-converting channels, ready-to-paste captions, voiceover scripts, and recurring weekly workflow.

The videos and cards render their figures from the generated benchmark data. The captions and scripts below make each claim without a figure; the live [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks) holds every number.

---

## 1. Complete Asset-to-Channel Matrix

| Asset (`marketing/assets/`)                                                           | Dimensions / Format            | Primary Platforms                                                     | Core Viral Hook                                                                                                             |
| ------------------------------------------------------------------------------------- | ------------------------------ | --------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| `videos/agent-race-grafana-1080p.mp4`                                                 | `1920×1080` MP4                | X, Bluesky, Reddit (`r/ClaudeCode`), LinkedIn, YouTube                | Split-screen race: Claude Code with `ast-codemap` finishes faster with fewer tokens; default search reads more              |
| `gifs/agent-race-grafana.gif`                                                         | `1040px` looping GIF           | GitHub PRs, Discord `#showcase`, Slack, Dev.to, Hashnode              | Zero-click auto-looping race right inside Markdown & chat                                                                   |
| `videos/lifecycle-guardrails-square.mp4` + `gifs/lifecycle-guardrails-square.gif`     | `1080×1080` MP4 + `760px` GIF  | X mobile feed, LinkedIn, Reddit, Claude Discord                       | Push > Pull: `SessionStart` → `PreToolUse` → `PostToolUse` catches & auto-fixes a boundary violation                        |
| `videos/zero-touch-install-1080p.mp4` + `gifs/zero-touch-install.gif`                 | `1920×1080` MP4 + `1040px` GIF | X reply #2, Quickstart embeds, Cursor/Zed forums                      | Eliminates setup friction: 1-line install → parallel `grafana/grafana` index → PageRank hubs                                |
| `videos/agent-battle-royale-1080p.mp4` + `gifs/agent-battle-royale.gif`               | `1920×1080` MP4 + `1040px` GIF | X, `r/AI_Agents`, `r/ChatGPTCoding`, Nous/Antigravity/Claude Discords | All 3 benchmarked harnesses race simultaneously, and each uses far fewer tokens and less wall time with `ast-codemap`       |
| `videos/polyglot-sql-cochange-1080p.mp4` + `gifs/polyglot-sql-cochange.gif`           | `1920×1080` MP4 + `1040px` GIF | `r/rust`, `r/golang`, `r/PostgreSQL`, X backend dev crowd             | Edit `.sql` migration → `Grep` finds no callers; `ast-codemap` catches `sqlx::query_file!`, `//go:embed` & `gix` co-changes |
| `videos/pagerank-context-crush-square.mp4` + `gifs/pagerank-context-crush-square.gif` | `1080×1080` MP4 + `760px` GIF  | `r/LocalLLaMA`, Cursor forum, X, LinkedIn                             | Grafana's `alerting/unified` tree crushed into a PageRank hub map that uses a tiny fraction of the tokens                   |
| `videos/vertical-short-grep-lie-9x16.mp4`                                             | `1080×1920` MP4                | **YouTube Shorts, Instagram Reels, TikTok, X Vertical**               | _"Your AI coding agent isn't dumb — Grep is lying to it."_ (partial vs. complete blast radius)                              |
| `videos/vertical-short-context-9x16.mp4`                                              | `1080×1920` MP4                | **YouTube Shorts, Instagram Reels, TikTok, X Vertical**               | PageRank shrinks an entire monorepo subsystem into a compact map — fully locally in Rust                                    |
| `images/05-terminal-shot-pretooluse-hook.png`                                         | `1600×900` PNG                 | X, Bluesky, LinkedIn (high-bookmark code shot)                        | The compact `PreToolUse` hook output before editing `FolderPath.tsx`                                                        |
| `images/06-terminal-shot-sql-cross-lang.png`                                          | `1600×900` PNG                 | X, `r/rust`, `r/golang`, Postgres channels                            | Split Rust `sqlx` + Go `//go:embed` + `codemap impact` output                                                               |
| `images/07-terminal-shot-boundaries-toml.png`                                         | `1600×900` PNG                 | X, LinkedIn, DevOps / Platform Eng groups                             | `.codemap.toml` `[[boundaries]]` + post-edit violation catch (type-only imports excluded from cycles)                       |
| `receipts/xray-receipt-{grafana-grafana,microsoft-vscode,ast-codemap}.{png,txt}`      | `1200×675` PNG + ASCII         | X, HN replies, Reddit, OSS Maintainer threads                         | Shareable diagnostic "X-Ray Receipt" for a git repo                                                                         |
| `codemap-linkedin-carousel.pdf`                                                       | 4-page PDF (`1080×1350`)       | LinkedIn Document Carousel, slides                                    | 4-slide swipe deck made from the portrait PNGs                                                                              |

---

## 2. Ready-to-Post Short-Form Video Captions (All `< 280` chars for X / Bluesky)

### A. `zero-touch-install-1080p.mp4`

```text
No daemon. No cloud upload. No Rust toolchain required.

1-line install -> `codemap init --local` -> indexes all of grafana/grafana in one parallel pass and ranks the top PageRank hubs:
```

_(Reply with: `brew install jmclaughlin724/tap/ast-codemap` + repo link)_

### B. `agent-battle-royale-1080p.mp4`

```text
We raced 3 AI coding agents simultaneously on grafana/grafana — default Glob/Grep vs. ast-codemap:

• Claude Code: far fewer turns & tokens · much faster
• Antigravity: fewer tokens · faster · complete recall
• Hermes: far fewer tokens · faster · higher recall

Watch all 3:
```

### C. `polyglot-sql-cochange-1080p.mp4`

```text
The silent production bug Grep can never catch:

You edit `db/002_active_users.sql`. Grep finds no code callers.

ast-codemap v0.5.6 links Rust `sqlx::query_file*!`, `include_str!`, Go `//go:embed`, AND rename-aware git co-changes into one local blast-radius graph:
```

### D. `pagerank-context-crush-square.mp4`

```text
Reading every file in Grafana's alerting/unified tree floods your agent's context.
Filename Glob (*index*) misses all of the real hubs.

`codemap map --focus` runs weighted PageRank and delivers the top hubs in a tiny fraction of the tokens:
```

### E. `vertical-short-grep-lie-9x16.mp4` (YouTube Shorts / Reels / TikTok)

- **Title:** `Why Grep misses most of the blast radius in AI coding agents (and how to fix it)`
- **Description / Tags:** `Tested on grafana/grafana and microsoft/vscode. ast-codemap is an MIT local Rust + SQLite AST graph for Claude Code, OpenAI Codex, Antigravity, Hermes, Cursor, and Zed. Repo: https://github.com/jmclaughlin724/ast-codemap #coding #ai #claudecode #rustlang #devtools #programming`

### F. `vertical-short-context-9x16.mp4` (YouTube Shorts / Reels / TikTok)

- **Title:** `Fit a huge monorepo subsystem into a compact map for AI coding agents`
- **Description / Tags:** `Weighted PageRank + AST body stripping, fully locally with 0 cloud bytes. Cuts total session tokens across Claude Code, Antigravity, and Hermes on grafana/grafana. Benchmarks: https://jmclaughlin724.github.io/ast-codemap/benchmarks Repo: https://github.com/jmclaughlin724/ast-codemap #aiagents #localllm #rust #softwareengineering #mcp`

---

## 3. Optional Short Founder Voiceover Scripts (For Shorts / Reels / Loom)

Adding a crisp human voiceover track that matches each vertical MP4's length (`ffmpeg -i video.mp4 -i voice.m4a -c:v copy -c:a aac -shortest out_vo.mp4`) lifts Shorts/Reels retention dramatically. Keep figures out of the voiceover: the video frames render them from the benchmark data.

### Voiceover A — For `vertical-short-grep-lie-9x16.mp4`

- **[Hook]** _"Your AI coding agent isn't dumb — `Grep` is lying to it."_
- **[Problem]** _"We tested default `Grep` on `grafana/grafana`. When editing `FolderPath.tsx`, `Grep` missed most of the real dependents and `Glob` missed almost every covering Jest suite, because most callers import through intermediate layers and barrels."_
- **[Fix]** _"So I built `ast-codemap` — a local Rust and SQLite AST graph. In one compact hook note, it hands Claude Code the callers and covering tests from the import graph, with fewer turns, fewer tokens, and less time."_
- **[Close]** _"Fully local, zero cloud bytes, MIT open source. Grab it on GitHub."_

### Voiceover B — For `vertical-short-context-9x16.mp4`

- **[Hook]** _"Stop stuffing an entire subsystem of raw code into your coding agent."_
- **[Fix]** _"`ast-codemap` parses your repo into a local SQLite graph in Rust, runs weighted PageRank, and strips function bodies down to a compact map that keeps the core hubs."_
- **[Proof]** _"Across three coding agents on Grafana, it cut total session tokens and wall-clock time for every one of them."_
- **[Close]** _"One command install, zero cloud uploads. Link in bio."_

---

## 4. Recurring Viral Series: "OSS Monorepo X-Ray of the Week"

Turn `ast-codemap` from a one-day launch spike into a repeatable weekly developer series using [`scripts/repo-receipt.mts`](https://github.com/jmclaughlin724/ast-codemap/blob/v0.5.5/scripts/repo-receipt.mts), which is in the `v0.5.5` tag:

### How to Generate a Fresh X-Ray Receipt

```bash
# 1. Clone any popular TypeScript, JavaScript, Rust, Python, or Go repository
git clone --depth=200 https://github.com/astral-sh/ruff.git /tmp/xray-ruff

# 2. Initialize locally (zero repo footprint) & generate both ASCII + 1200×675 PNG receipt
(cd /tmp/xray-ruff && codemap init --local && codemap index --full)
git clone --branch v0.5.5 --depth=1 https://github.com/jmclaughlin724/ast-codemap.git /tmp/ast-codemap-v0.5.5
(cd /tmp/ast-codemap-v0.5.5 && npm ci && npm run marketing:receipt -- /tmp/xray-ruff)
```

This writes `/tmp/ast-codemap-v0.5.5/marketing/assets/receipts/xray-receipt-xray-ruff.{png,txt}` automatically.

### 5 High-Engagement Target Repos for Weeks 1–5

1. **Week 1:** `grafana/grafana` & `microsoft/vscode` _(already pre-generated: `marketing/assets/receipts/xray-receipt-{grafana-grafana,microsoft-vscode}.{png,txt}`)_
2. **Week 2:** `astral-sh/ruff` (Rust monorepo — huge `r/rust` + Python crossover engagement)
3. **Week 3:** `vercel/next.js` (TypeScript + Rust turbo monorepo — massive barrel & workspace graph)
4. **Week 4:** `supabase/supabase` (TypeScript + PostgreSQL `.sql` migrations — showcases `.sql` co-change history)
5. **Week 5:** `denoland/deno` (Rust + TypeScript hybrid — showcases polyglot indexing)

### Weekly Post Template (Attach `xray-receipt-<repo>.png`)

```text
Monorepo X-Ray #<N>: <owner>/<repo> scanned fully locally in <cold_ms> ms with ast-codemap.

• Top architectural hub: `<#1 hub>` (<importers> direct importers · <reach> transitive reach)
• Highest blast-radius file: `<hotspot>` (<deps> dependents · <tests> covering tests)
• Most surprising git co-change pair: `<a>` <-> `<b>` (<degree>%)

Reply with your favorite open-source repo and I'll X-Ray it next — or run `codemap init --local && codemap map` on your own repo: https://github.com/jmclaughlin724/ast-codemap
```
