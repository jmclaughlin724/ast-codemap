# `ast-codemap` Tier 1 & Tier 2 Launch Kit (`v0.5.6`)

Everything needed to publish `ast-codemap` across **Tier 1 (Ecosystem Registries & Directories)** and **Tier 2 (High-Velocity Launch Channels)**. The copy in this kit states each benchmark claim without its figure and links to the live [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks), which reads every `grafana/grafana` and `microsoft/vscode` figure from the generated benchmark data.

## Quick Regenerate Commands

```bash
# 1. Regenerate Open Graph & GitHub Social Preview cards (public/og/*.png)
npm run og

# 2. Regenerate all Tier 2 social PNG cards, H.264 MP4 videos, and looping GIFs
npm run marketing:assets

# 3. Generate live Repo X-Ray Receipts (ASCII + 1200×675 PNG) for this repo + grafana/grafana + microsoft/vscode (or pass any repo path)
npm run marketing:receipt -- --all-presets
```

## Directory Map

### Pre-Launch & In-Repo Distribution Assets

- `public/og/social-card.png` (`1200×630`) — Default docs site & link-unfurl Open Graph card
- `public/og/benchmarks-card.png` (`1200×630`) — `/benchmarks` Open Graph card
- `public/og/github-social-preview.png` (`1280×640`) — Upload in GitHub `Settings → General → Social preview`
- `server.json` — Official MCP Registry manifest (`io.github.jmclaughlin724/ast-codemap`, synced by `npm run release:prepare`)
- `glama.json` — Glama.ai MCP server ownership manifest
- `scripts/install.sh` — Standalone SHA-256-verified binary installer for Apple Silicon and Intel Macs (no Rust toolchain required)
- `Cargo.toml` `[package.metadata.binstall]` — Prebuilt binary support for `cargo binstall ast-codemap`

### Tier 1 — Ecosystem Registries & Directories (`marketing/tier-1-registries/`)

Seed these **before** public launch day so searchers find `ast-codemap` natively inside MCP directories, agent marketplaces, and Rust/CLI lists:

- [mcp-registries.md](tier-1-registries/mcp-registries.md) — Official MCP Registry (`mcp-publisher`), Smithery, Glama, PulseMCP (directory + newsletter pitch), `mcp.so`, `cursor.directory`, and exact PR diffs for `punkpeye/awesome-mcp-servers`, `wong2/awesome-mcp-servers`, and `appcypher/awesome-mcp-servers`
- [agent-ecosystems.md](tier-1-registries/agent-ecosystems.md) — `hesreallyhim/awesome-claude-code`, Claude Developers Discord, Nous Research / Hermes Discord `#showcase`, OpenAI Codex & Google Antigravity posts, and Cursor / Windsurf / Cline / Zed copy-paste recipes
- [rust-and-package-ecosystems.md](tier-1-registries/rust-and-package-ecosystems.md) — GitHub repo metadata & topics checklist, Homebrew tap formula (`Formula/ast-codemap.rb`, `brew install jmclaughlin724/tap/ast-codemap`), Oxc `"Who's using Oxc"` showcase entry, `rust-unofficial/awesome-rust`, and `agarrharr/awesome-cli-apps`

### Tier 2 — Visuals, Videos, GIFs, Receipts, Carousel PDF & Launch Copy (`marketing/tier-2-launch/` & `marketing/assets/`)

- **Generated 16:9 Social & Terminal Shot Graphics (`marketing/assets/images/`, `1600×900`):**
  - `01-anatomy-missed-blast-radius.png` — Why `Grep` misses most of the blast radius & `Glob` misses the covering tests behind `index.ts` barrels
  - `02-headless-agent-scorecard.png` — Headless A/B benchmark scorecard across Claude Code, Google Antigravity, and Nous Hermes Agent
  - `03-codemap-vs-lsp-grep-rag.png` — Decision matrix: `ast-codemap` vs. Editor LSP vs. `Glob`/`Grep` vs. Cloud Vector RAG
  - `04-ecosystem-architecture.png` — One local Rust + SQLite WAL (`index-v*.sqlite3`) binary feeding every coding agent harness, `codemap lsp`, and CI (`0 cloud bytes`)
  - `05-terminal-shot-pretooluse-hook.png` — The compact `PreToolUse` note injected before editing `FolderPath.tsx`
  - `06-terminal-shot-sql-cross-lang.png` — Split Rust `sqlx::query_file!` + Go `//go:embed` + `codemap impact` terminal shot
  - `07-terminal-shot-boundaries-toml.png` — Split `.codemap.toml` `[[boundaries]]` + post-edit violation check (type-only imports excluded from cycles)
- **Generated 4:5 Portrait Carousel & PDF (`marketing/assets/images/` & `marketing/assets/`):**
  - `linkedin-slide-01-hook.png` through `linkedin-slide-04-local-rollout.png` — LinkedIn & Reddit swipe deck
  - `codemap-linkedin-carousel.pdf` — 4-page LinkedIn Document Carousel PDF generated directly by `npm run marketing:assets` and hashed in `marketing/assets/manifest.json`
- **Rendered H.264 Launch Videos (`marketing/assets/videos/`, `24 fps yuv420p +faststart`) + Looping GIFs (`marketing/assets/gifs/`):**
  - `agent-race-grafana-1080p.mp4` (`1920×1080`) + `gifs/agent-race-grafana.gif` — Split-screen `grafana/grafana` `FolderPath.tsx` race
  - `lifecycle-guardrails-square.mp4` (`1080×1080`) + `gifs/lifecycle-guardrails-square.gif` — Fluid `SessionStart` → `PreToolUse` → `PostToolUse` + auto-fix diff
  - `zero-touch-install-1080p.mp4` (`1920×1080`) + `gifs/zero-touch-install.gif` — 1-line install → parallel index → PageRank map
  - `agent-battle-royale-1080p.mp4` (`1920×1080`) + `gifs/agent-battle-royale.gif` — Simultaneous race across the benchmarked coding agents
  - `polyglot-sql-cochange-1080p.mp4` (`1920×1080`) + `gifs/polyglot-sql-cochange.gif` — `.sql` migration edit catching `sqlx`, `//go:embed` & `gix` co-changes
  - `pagerank-context-crush-square.mp4` (`1080×1080`) + `gifs/pagerank-context-crush-square.gif` — PageRank context crush of Grafana's `alerting/unified` feature tree into a compact hub map
  - `vertical-short-grep-lie-9x16.mp4` (`1080×1920`) — Vertical 9:16 Short/Reel/TikTok (_"Your coding agent isn't dumb — Grep is lying to it"_)
  - `vertical-short-context-9x16.mp4` (`1080×1920`) — Vertical 9:16 Short/Reel/TikTok on PageRank context compression for coding agents
- **Viral Repo X-Ray Receipts (`marketing/assets/receipts/`):**
  - `xray-receipt-ast-codemap.{png,txt}`, `xray-receipt-grafana-grafana.{png,txt}` & `xray-receipt-microsoft-vscode.{png,txt}` — `1200×675` PNG cards + copy-paste ASCII receipts (generate for any repo via `npm run marketing:receipt -- /path/to/repo`, tracked in `marketing/assets/manifest.json`)
- **Ready-to-Publish Copy (`marketing/tier-2-launch/`):**
  - [shareable-video-and-content-playbook.md](tier-2-launch/shareable-video-and-content-playbook.md) — Asset-to-channel matrix, captions for every video, short voiceover scripts, and the weekly OSS Monorepo X-Ray series playbook
  - [hacker-news-show-hn.md](tier-2-launch/hacker-news-show-hn.md) — Show HN titles, first comment, and FAQ answers for top HN objections
  - [x-and-bluesky-threads.md](tier-2-launch/x-and-bluesky-threads.md) — Character-counted 6-post X & Bluesky launch threads + 3 follow-up standalone posts
  - [reddit-posts.md](tier-2-launch/reddit-posts.md) — Subreddit-native posts for `r/ClaudeCode`/`r/ClaudeAI`, `r/rust`, `r/LocalLLaMA`, `r/ChatGPTCoding`/`r/cursor`/`r/AI_Agents`, and `r/programming`/`r/ExperiencedDevs`
  - [linkedin-post.md](tier-2-launch/linkedin-post.md) — Engineering leader / staff engineer post + 4-slide PDF carousel instructions
  - [flagship-benchmark-article.md](tier-2-launch/flagship-benchmark-article.md) — Complete technical engineering essay ready for blog / Dev.to / Hashnode / Substack
  - [github-actions-ci-recipe.md](tier-2-launch/github-actions-ci-recipe.md) — Turnkey GitHub Actions PR gate for import cycles, broken internal imports, and `.codemap.toml` `[[boundaries]]`

## Execution Checklist

- [x] Commit & push updated `public/og/*.png`, `docs/images/*.svg`, `server.json`, `glama.json`, `scripts/install.{sh,ps1}`, `Cargo.toml` binstall metadata, and redesigned billboard visuals (`marketing/assets/*`)
- [x] Apply GitHub Repo description, homepage, 12 topics in [rust-and-package-ecosystems.md](tier-1-registries/rust-and-package-ecosystems.md), and upload redesigned `public/og/github-social-preview.png` in GitHub `Settings → General → Social preview`
- [x] Publish to Official MCP Registry (`mcp-publisher publish`, `io.github.jmclaughlin724/ast-codemap@0.3.1`) and launch `jmclaughlin724/homebrew-tap` (`brew install jmclaughlin724/tap/ast-codemap`)
- [x] Audit & seed web MCP directories (Glama.ai indexed at `glama.ai/mcp/servers/jmclaughlin724/ast-codemap` — ready to claim via GitHub OAuth; PulseMCP auto-syncs Official MCP Registry; Smithery retired; `mcp.so` paid-only; `cursor.directory` → `grok-build.directory`)
- [x] Submit eligible Awesome-list & ecosystem entries (`punkpeye/awesome-mcp-servers` PR #22202, `oxc-project/oxc` Discussion #31007; remaining repos archived, PRs disabled, or eligibility-gated — `awesome-claude-code` manual form eligible `2026-12-13`, `awesome-rust` requires `> 50` stars)
- [ ] Launch Wave 1 (LinkedIn published; X 6-post thread & `r/ClaudeCode` staged; remaining: Bluesky, Nous/Claude Discord, Show HN, staggered `r/rust` + TWiR)
- [ ] Launch Wave 2 (Publish `flagship-benchmark-article.md` → `r/programming` + newsletters; staggered `r/LocalLLaMA` + `r/cursor` + Lifecycle Guardrails video)
