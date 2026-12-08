# `ast-codemap` Tier 1 & Tier 2 Launch Kit (`v0.3.1`)

Everything needed to publish `ast-codemap` across **Tier 1 (Ecosystem Registries & Directories)** and **Tier 2 (High-Velocity Launch Channels)** with consistent, verified `v0.3.1` benchmark data from `facebook/react` (`edae846a9a`, 4,584 AST source files / 7,164 tracked work-tree files).

## Quick Regenerate Commands

```bash
# 1. Regenerate Open Graph & GitHub Social Preview cards (public/og/*.png)
npm run og

# 2. Regenerate all Tier 2 social PNG cards (12), H.264 MP4 videos (8), and looping GIFs (6)
npm run marketing:assets

# 3. Generate live Repo X-Ray Receipts (ASCII + 1200×675 PNG) for this repo + facebook/react (or pass any repo path)
npm run marketing:receipt -- --all-presets
```

## Directory Map

### Pre-Launch & In-Repo Distribution Assets
- `public/og/social-card.png` (`1200×630`) — Default docs site & link-unfurl Open Graph card
- `public/og/benchmarks-card.png` (`1200×630`) — `/benchmarks` Open Graph card
- `public/og/github-social-preview.png` (`1280×640`) — Upload in GitHub `Settings → General → Social preview`
- `server.json` — Official MCP Registry manifest (`io.github.jmclaughlin724/ast-codemap`, synced by `npm run release:prepare`)
- `glama.json` — Glama.ai MCP server ownership manifest
- `scripts/install.sh` & `scripts/install.ps1` — Standalone SHA-256-verified binary installers (no Rust toolchain required)
- `Cargo.toml` `[package.metadata.binstall]` — Prebuilt binary support for `cargo binstall ast-codemap`

### Tier 1 — Ecosystem Registries & Directories (`marketing/tier-1-registries/`)
Seed these **before** public launch day so searchers find `ast-codemap` natively inside MCP directories, agent marketplaces, and Rust/CLI lists:
- [mcp-registries.md](tier-1-registries/mcp-registries.md) — Official MCP Registry (`mcp-publisher`), Smithery, Glama, PulseMCP (directory + newsletter pitch), `mcp.so`, `cursor.directory`, and exact PR diffs for `punkpeye/awesome-mcp-servers`, `wong2/awesome-mcp-servers`, and `appcypher/awesome-mcp-servers`
- [agent-ecosystems.md](tier-1-registries/agent-ecosystems.md) — `hesreallyhim/awesome-claude-code`, Claude Developers Discord, Nous Research / Hermes Discord `#showcase`, OpenAI Codex & Google Antigravity posts, and Cursor / Windsurf / Cline / Zed copy-paste recipes
- [rust-and-package-ecosystems.md](tier-1-registries/rust-and-package-ecosystems.md) — GitHub repo metadata & topics checklist, Homebrew tap formula (`Formula/ast-codemap.rb`, `brew install jmclaughlin724/tap/ast-codemap`), Oxc `"Who's using Oxc"` showcase entry, `rust-unofficial/awesome-rust`, and `agarrharr/awesome-cli-apps`

### Tier 2 — Visuals, Videos, GIFs, Receipts, Interactive Demo & Launch Copy (`marketing/tier-2-launch/` & `marketing/assets/`)
- **Generated 16:9 Social & Terminal Shot Graphics (`marketing/assets/images/`, `1600×900`):**
  - `01-anatomy-missed-blast-radius.png` — Why `Grep` misses 92% of blast radius & `Glob` misses 100% of tests behind `index.ts` barrels
  - `02-headless-4-agent-scorecard.png` — Headless A/B benchmark scorecard across Claude Code, Codex, Antigravity, and Hermes
  - `03-codemap-vs-lsp-grep-rag.png` — Decision matrix: `ast-codemap` vs. Editor LSP vs. `Glob`/`Grep` vs. Cloud Vector RAG
  - `04-ecosystem-architecture.png` — One local Rust + SQLite v3 binary feeding every coding agent harness + CI (`0 cloud bytes`)
  - `05-terminal-shot-pretooluse-hook.png` — Exact `455`-token `PreToolUse` note injected in `4.1 ms` before editing `Pipeline.ts`
  - `06-terminal-shot-sql-cross-lang.png` — Split Rust `sqlx::query_file!` + Go `//go:embed` + `codemap impact` terminal shot
  - `07-terminal-shot-boundaries-toml.png` — Split `.codemap.toml` `[[boundaries]]` + `9.9 ms` violation check (`0` false cycles on `1,321` `import type`)
  - `08-team-token-roi-calculator.png` — Scaled solo / 10-dev / 50-dev monthly token, wait-time, and Opus cost savings table
- **Generated 4:5 Portrait Carousel (`marketing/assets/images/`, `1080×1350`):**
  - `linkedin-slide-01-hook.png` through `linkedin-slide-04-rollout.png` — LinkedIn & Reddit swipe deck
- **Rendered H.264 Launch Videos (`marketing/assets/videos/`, `24 fps yuv420p +faststart`) + 6 Looping GIFs (`marketing/assets/gifs/`):**
  - `agent-race-react-1080p.mp4` (`1920×1080`, 23.8s) + `gifs/agent-race-react.gif` — Split-screen `facebook/react` `Pipeline.ts` race
  - `lifecycle-guardrails-square.mp4` (`1080×1080`, 18.0s) + `gifs/lifecycle-guardrails-square.gif` — Fluid `SessionStart` → `PreToolUse` → `PostToolUse` + auto-fix diff
  - `zero-touch-install-1080p.mp4` (`1920×1080`, 15.5s) + `gifs/zero-touch-install.gif` — 1-line install → `868 ms` parallel index → PageRank map
  - `four-agent-battle-royale-1080p.mp4` (`1920×1080`, 18.5s) + `gifs/four-agent-battle-royale.gif` — Simultaneous 2×2 race across all 4 coding agents
  - `polyglot-sql-cochange-1080p.mp4` (`1920×1080`, 17.0s) + `gifs/polyglot-sql-cochange.gif` — `.sql` migration edit catching `sqlx`, `//go:embed` & `gix` co-changes
  - `pagerank-context-crush-square.mp4` (`1080×1080`, 16.0s) + `gifs/pagerank-context-crush-square.gif` — `378,667` → `2,436` tokens (`155.4×` smaller) context crush
  - `vertical-short-grep-lie-9x16.mp4` (`1080×1920`, 19.0s) — Vertical 9:16 Short/Reel/TikTok (*"Your coding agent isn't dumb — Grep is lying to it"*)
  - `vertical-short-155x-context-9x16.mp4` (`1080×1920`, 17.0s) — Vertical 9:16 Short/Reel/TikTok (*"Fit a 131-file compiler into 2,436 tokens"*)
- **Viral Repo X-Ray Receipts (`marketing/assets/receipts/`):**
  - `xray-receipt-ast-codemap.{png,txt}` & `xray-receipt-facebook-react.{png,txt}` — `1200×675` PNG cards + copy-paste ASCII receipts (generate for any repo via `npm run marketing:receipt -- /path/to/repo`)
- **Standalone Interactive HTML Playground (`marketing/assets/interactive/`):**
  - [codemap-interactive-demo.html](assets/interactive/codemap-interactive-demo.html) — Zero-dependency offline/embeddable A/B race simulator, 4-harness telemetry explorer, and Team ROI Calculator
- **Ready-to-Publish Copy (`marketing/tier-2-launch/`):**
  - [shareable-video-and-content-playbook.md](tier-2-launch/shareable-video-and-content-playbook.md) — Asset-to-channel matrix, captions for all 8 videos, 20s voiceover scripts, and the weekly OSS Monorepo X-Ray series playbook
  - [hacker-news-show-hn.md](tier-2-launch/hacker-news-show-hn.md) — Show HN titles, first comment, and FAQ answers for top HN objections
  - [x-and-bluesky-threads.md](tier-2-launch/x-and-bluesky-threads.md) — Character-counted 6-post X & Bluesky launch threads + 3 follow-up standalone posts
  - [reddit-posts.md](tier-2-launch/reddit-posts.md) — Subreddit-native posts for `r/ClaudeCode`/`r/ClaudeAI`, `r/rust`, `r/LocalLLaMA`, `r/ChatGPTCoding`/`r/cursor`/`r/AI_Agents`, and `r/programming`/`r/ExperiencedDevs`
  - [linkedin-post.md](tier-2-launch/linkedin-post.md) — Engineering leader / staff engineer post + 4-slide PDF carousel instructions
  - [flagship-benchmark-article.md](tier-2-launch/flagship-benchmark-article.md) — Complete ~1,800-word technical engineering essay ready for blog / Dev.to / Hashnode / Substack
  - [github-actions-ci-recipe.md](tier-2-launch/github-actions-ci-recipe.md) — Turnkey GitHub Actions PR gate for import cycles, broken internal imports, and `.codemap.toml` `[[boundaries]]`

## Execution Checklist

- [x] Commit & push updated `public/og/*.png`, `docs/images/*.svg`, `server.json`, `glama.json`, `scripts/install.{sh,ps1}`, `Cargo.toml` binstall metadata, and redesigned billboard visuals (`marketing/assets/*`)
- [x] Apply GitHub Repo description, homepage, 12 topics in [rust-and-package-ecosystems.md](tier-1-registries/rust-and-package-ecosystems.md), and generate redesigned `public/og/github-social-preview.png` (re-upload in GitHub `Settings → General → Social preview` after signing in)
- [x] Publish to Official MCP Registry (`mcp-publisher publish`, `io.github.jmclaughlin724/ast-codemap@0.3.1`) and launch `jmclaughlin724/homebrew-tap` (`brew install jmclaughlin724/tap/ast-codemap`)
- [x] Audit & seed web MCP directories (Glama.ai indexed at `glama.ai/mcp/servers/jmclaughlin724/ast-codemap` — ready to claim via GitHub OAuth; PulseMCP auto-syncs Official MCP Registry; Smithery retired; `mcp.so` paid-only; `cursor.directory` → `grok-build.directory`)
- [x] Submit eligible Awesome-list & ecosystem entries (`punkpeye/awesome-mcp-servers` PR #22202, `oxc-project/oxc` Discussion #31007; remaining repos archived, PRs disabled, or eligibility-gated — `awesome-claude-code` manual form eligible `2026-12-13`, `awesome-rust` requires `> 50` stars)
- [ ] Launch Wave 1 (LinkedIn published; X 6-post thread & `r/ClaudeCode` staged; remaining: Bluesky, Nous/Claude Discord, Show HN, staggered `r/rust` + TWiR)
- [ ] Launch Wave 2 (Publish `flagship-benchmark-article.md` → `r/programming` + newsletters; staggered `r/LocalLLaMA` + `r/cursor` + Lifecycle Guardrails video)
