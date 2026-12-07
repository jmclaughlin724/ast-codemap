<p>
  <a href="https://jmclaughlin724.github.io/code-map">
    <img src="assets/logo.svg" alt="codemap" width="44" height="44" />
  </a>
</p>

# codemap

[![crates.io](https://img.shields.io/crates/v/code-map?style=flat-square&color=F26A1B&labelColor=141414)](https://crates.io/crates/code-map)
[![Docs](https://img.shields.io/badge/docs-live-141414?style=flat-square&labelColor=F26A1B)](https://jmclaughlin724.github.io/code-map/)
[![CI](https://img.shields.io/github/actions/workflow/status/jmclaughlin724/code-map/ci.yml?branch=master&style=flat-square&labelColor=141414)](https://github.com/jmclaughlin724/code-map/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-141414?style=flat-square&labelColor=67665F)](LICENSE)

[Documentation](https://jmclaughlin724.github.io/code-map/) &middot; [AI Setup Prompt](#set-up-with-your-ai-agent) &middot; [Quickstart](#install) &middot; [Benchmarks](#default-ai-agent-search-vs-codemap) &middot; [Releases](https://github.com/jmclaughlin724/code-map/releases)

**Stop letting AI coding agents burn tokens on blind `Glob`/`Grep` guesswork — give them instant, 100%-accurate repo context (blast radius, covering tests, architecture hubs, `CODEOWNERS`, and git co-changes) in one local Rust binary.**

By default, **Claude Code**, **OpenAI Codex**, **Google Antigravity**, and **Nous Hermes Agent** research repositories by guessing filenames (`Glob`), scanning raw text (`Grep`), and reading whole files (`Read`). Text search misses real imports, path aliases (`@/...`), barrel re-exports (`index.ts`), multi-hop tests, and git commit history — burning tens of thousands of tokens while **missing 57–94% of affected files and tests**.

**`codemap`** parses your **TypeScript, JavaScript, Rust, Python, Go, and SQL** code — plus every non-ignored work-tree file for `CODEOWNERS`, ownership, and `.git` history — into a local SQLite index, stays fresh in milliseconds, and delivers exact answers automatically via **lifecycle hooks, 7 read-only MCP tools, and a CLI**.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/agent-vs-codemap-race-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="docs/images/agent-vs-codemap-race.svg" />
  <img alt="Head-to-head comparison: Default AI Agent Search vs. codemap on facebook/react" src="docs/images/agent-vs-codemap-race.svg" width="1120" />
</picture>

---

## How it works

You don't need a background server, cloud account, or external language plugins. Everything runs locally on your machine in three simple steps:

1. **Builds a local map in under a second** — `codemap` reads your source files, `CODEOWNERS`, and git commit history into a gitignored local file (`.codemap/index-v3.sqlite3`). Instead of storing full code bodies, it saves compact function/type/DDL outlines, real import and SQL catalog connections, test links, and which files historically change together.
2. **Updates only what changed in milliseconds** — Every time your agent asks a question or edits a file, `codemap` checks file timestamps (~36 ms across 4,584 files in `facebook/react`). Unchanged files are skipped; edited files re-index in ~10 ms.
3. **Delivers answers automatically** — Lifecycle hooks brief your agent when a session starts, warn it before an edit (*who imports this file, which tests cover it, who owns it, and what `.sql`/config files usually change with it*), and check for broken imports or architecture violations right after every edit — alongside 7 read-only MCP tools and a full CLI.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/how-it-works-explainer-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="docs/images/how-it-works-explainer.svg" />
  <img alt="Step-by-step visual explainer showing how codemap builds a local SQLite map and runs across every agent turn" src="docs/images/how-it-works-explainer.svg" width="1120" />
</picture>

> **Works alongside LSP:** `codemap` answers repository structure, blast radius, tests, ownership, and commit history. Go-to-definition, symbol references, and compiler type errors still come from your editor or agent's LSP tool.

---

## Default AI Agent Search vs. `codemap`

Instead of guessing from synthetic prompts, we benchmarked how a default agent searches (`Glob` + `Grep` + `Read`) directly against `codemap` on **`facebook/react`** (4,584 source files, pinned at `edae846a9a`) and a 60-commit coupling repository:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/chart-accuracy-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="docs/images/chart-accuracy.svg" />
  <img alt="Finding accuracy chart comparing default agent Glob/Grep search vs. codemap" src="docs/images/chart-accuracy.svg" width="1040" />
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/chart-context-reduction-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="docs/images/chart-context-reduction.svg" />
  <img alt="Context payload reduction chart comparing default agent search bytes vs. codemap" src="docs/images/chart-context-reduction.svg" width="1040" />
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/chart-latencies-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="docs/images/chart-latencies.svg" />
  <img alt="Criterion microbenchmark latencies for codemap on facebook/react" src="docs/images/chart-latencies.svg" width="1040" />
</picture>

### Interactive drill-downs

<details>
<summary><strong>1. Why Grep misses 92% of blast radius and 86% of tests on <code>Pipeline.ts</code></strong></summary>

- **What a default agent tries:** Running `Glob "*pipeline*test*"` on `facebook/react` matches two unrelated compiler error fixtures (`error.handle-unexpected-exception-pipeline.*`) and **0 of the 21 real test suites**. Running `Grep "Pipeline"` matches 40 files repo-wide — 27 are comments, docs, or unrelated packages, while **136 real downstream dependents** (and 18 of the 21 covering test suites, including cross-package workspace consumers and multi-hop tests like `DisjointSet-test.ts`, `CodegenReactiveFunction-test.ts`, `Logger-test.ts`, and `parseConfigPragma-test.ts`) import `Pipeline.ts` indirectly through `Entrypoint/index.ts` or workspace package specifiers without ever mentioning `"Pipeline"` in their text.
- **What `codemap` does:** Follows resolved AST and workspace `package.json` import edges (`tsconfig.json` `paths`, ESM `.js` → `.ts` aliases, and pure barrel symbol filtering — even with no `node_modules`) to return all **148 dependents** and all **21 test suites** in a `2.1 KB` (`455`-token) automatic pre-edit hook note (or `38.1 ms` in-process).

</details>

<details>
<summary><strong>2. Why filename heuristics miss 80% of real architecture hubs</strong></summary>

- **What a default agent tries:** Looking for `*index*` and `*Entrypoint*` files in `babel-plugin-react-compiler/src` returns 17 files, hitting only **2 of the top 10** most-imported modules (`index.ts`, `HIR/index.ts`). It completely misses the real backbone of the compiler (`HIR/HIR.ts`, `CompilerError.ts`, `Utils/Result.ts`, `HIR/SourceLocation.ts`, `HIR/Environment.ts`, `HIR/Types.ts`, `HIR/visitors.ts`).
- **What `codemap` does:** Runs weighted PageRank over the actual import graph in **7.6 ms** and returns all **10 / 10** core hubs with compact public signatures (`9.4 KB` / `2,436` tokens vs. `1.68 MB` / `378,667` tokens for the package — **179× smaller bytes · 155× fewer tokens**).

</details>

<details>
<summary><strong>3. Catching hidden <code>.sql</code> co-changes, layer violations, and real import cycles</strong></summary>

- **Non-code co-changes:** Database migrations (`.sql`), schemas (`.proto`), and configs rarely share code identifiers with the `.ts`/`.rs`/`.py`/`.go` files that change alongside them. `codemap` tracks commit history chronologically via `gix` (preserving history across `git mv` renames) to flag coupled files automatically.
- **Zero false cycles on types:** `facebook/react` has **1,321 `import type` statements**. Naive text-based cycle checkers treat those as runtime dependencies; `codemap` checks only load-time edges (and ignores Python `if TYPE_CHECKING:` blocks) while enforcing custom `.codemap.toml` `[[boundaries]]` rules in **9.9 ms** right after every edit.

</details>

<details>
<summary><strong>4. Reproduce every benchmark number on your own machine</strong></summary>

```bash
# Head-to-head accuracy and payload comparison (auto-fetches pinned React commit)
cargo run --release --example agent_vs_codemap

# Full Criterion microbenchmark suite (cold sync, resync, PageRank, CODEOWNERS, hooks, history)
cargo bench --bench codemap
```

</details>

---

## Install

### Set up with your AI agent

Expand your coding agent below and click GitHub's copy button in the top-right corner of the prompt block:

<details open>
<summary><img src="public/agents/claude.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Claude Code</strong> — copy setup prompt</summary>

```text
Install and configure `codemap` (https://github.com/jmclaughlin724/code-map) in Claude Code for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `cargo` is installed: run `cargo install code-map`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/code-map/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Enable the `codemap` Claude Code plugin at **user-level** scope (install once; lifecycle hooks stay silent in uninitialized repos), unless I asked for project-committed team scope:
   - Run `claude plugin marketplace add jmclaughlin724/code-map && claude plugin install --scope user codemap@code-map`.
   - (Use `--scope project` only if sharing enablement via `.claude/settings.json`, or `--scope local` for this repo privately. If configuring standalone MCP instead of the plugin, run `claude mcp add --scope user --transport stdio codemap -- codemap mcp`.)

3. Activate and verify `codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/code-map/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/codex.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>OpenAI Codex</strong> — copy setup prompt</summary>

```text
Install and configure `codemap` (https://github.com/jmclaughlin724/code-map) in OpenAI Codex for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `cargo` is installed: run `cargo install code-map`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/code-map/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Enable the `codemap` OpenAI Codex plugin at **user-level** scope (`~/.codex/` — install once; lifecycle hooks stay silent in uninitialized repos), unless I asked for project-committed team scope:
   - Run `codex plugin marketplace add jmclaughlin724/code-map && codex plugin add codemap@code-map`.
   - (If the Codex plugin CLI is unavailable, register standalone MCP via `codex mcp add codemap -- codemap mcp`. For project-committed team config, declare `[mcp_servers.codemap]` in `.codex/config.toml` and `codemap hook --agent codex` entries in `.codex/hooks.json`.)

3. Activate and verify `codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/code-map/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/antigravity.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Google Antigravity</strong> — copy setup prompt</summary>

```text
Install and configure `codemap` (https://github.com/jmclaughlin724/code-map) in Google Antigravity for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `cargo` is installed: run `cargo install code-map`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/code-map/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Install the `codemap` Antigravity plugin into your **user-level** profile (`~/.gemini/config/plugins/` — install once; hooks stay silent in uninitialized repos):
   - Clone `https://github.com/jmclaughlin724/code-map.git` to `~/.local/share/code-map` (or `git -C ~/.local/share/code-map pull --ff-only` if already present), then run `agy plugin install ~/.local/share/code-map`.
   - (If `agy` CLI is not on PATH, register `"codemap": { "command": "codemap", "args": ["mcp"] }` under `"mcpServers"` in `~/.gemini/config/mcp_config.json`. Pass this workspace's path in the `repo` argument when calling `codemap` MCP tools.)

3. Activate and verify `codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/code-map/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/hermes.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Nous Hermes Agent</strong> — copy setup prompt</summary>

```text
Install and configure `codemap` (https://github.com/jmclaughlin724/code-map) in Nous Hermes Agent for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `cargo` is installed: run `cargo install code-map`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/code-map/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Install and enable the portable Agent Plugins v1 `codemap` package at the **user level** (`~/.hermes/` — install once; hooks stay silent in uninitialized repos):
   - Run `hermes plugins install jmclaughlin724/code-map && hermes plugins enable codemap`.
   - (Optionally wire `pre_llm_call` -> `codemap hook --agent hermes session-start` and `post_tool_call` (`write_file|patch`) -> `codemap hook --agent hermes post-edit` in `~/.hermes/config.yaml`, then verify with `hermes hooks doctor`. Pass this workspace's path in the `repo` argument when calling `codemap` MCP tools.)

3. Activate and verify `codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/code-map/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/mcp.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Other MCP Agents</strong> (Cursor, Windsurf, Cline, Zed, Claude Desktop) — copy setup prompt</summary>

```text
Install and configure `codemap` (https://github.com/jmclaughlin724/code-map) via MCP for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `cargo` is installed: run `cargo install code-map`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/code-map/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Register `codemap` as a **user-level** stdio MCP server in your coding agent's MCP configuration (install once; `codemap` activates only in initialized repositories), unless I asked for a project-committed MCP config:
   - Command: `codemap`, Args: `["mcp"]` (for example `{ "mcpServers": { "codemap": { "command": "codemap", "args": ["mcp"] } } }`).
   - Pass this workspace's root path in the `repo` argument when calling `codemap` MCP tools (`repo_map`, `file_context`, `impact`, `symbol_search`, `owners`, `commands`, `diagnostics`).

3. Activate and verify `codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/code-map/llms.txt if you need configuration or MCP tool details.
```

</details>

### User-level vs. project-level scope

- **Install the CLI & plugin once at the user level (recommended):** `codemap` is strictly opt-in per repo — in any directory without `.codemap.toml` or `.codemap/config.toml`, lifecycle hooks exit silently with zero token or disk overhead. Use project-scoped plugin/MCP configs (`claude plugin install --scope project`, `.mcp.json`, or `.codex/config.toml` + `.codex/hooks.json`) only when you want teammates cloning a repo to inherit the integration automatically.
- **Activate indexing per project:** Run `codemap init` (commits `.codemap.toml` for team-shared boundaries, excludes, and CI) or `codemap init --local` (writes gitignored `.codemap/config.toml` for personal or OSS use with zero repo footprint).

### Manual CLI & plugin install

Prebuilt binaries for **macOS (Apple Silicon & Intel)**, **Linux (`x86_64` & `aarch64`)**, and **Windows (`x86_64` & `aarch64`)** are published on [GitHub Releases](https://github.com/jmclaughlin724/code-map/releases) with `SHA256SUMS`. When installed as an agent plugin, `scripts/codemap` (macOS/Linux) and `scripts/codemap.cmd` / `scripts/codemap.ps1` (Windows) automatically download and SHA-256-verify the matching release binary — **no Rust toolchain required** (falling back to `cargo build --release` when developing from source).

To install the standalone `codemap` CLI onto your `PATH` (or grab a binary directly from [Releases](https://github.com/jmclaughlin724/code-map/releases)):

```bash
# macOS / Linux (prebuilt SHA-256-verified binary — no Rust toolchain required)
curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/code-map/master/scripts/install.sh | sh

# Windows PowerShell (prebuilt SHA-256-verified binary)
# irm https://raw.githubusercontent.com/jmclaughlin724/code-map/master/scripts/install.ps1 | iex

# Or install via Cargo / cargo-binstall
cargo install code-map
# cargo binstall code-map
```

Then enable the plugin in your agent of choice:

#### Claude Code

```bash
# Recommended: install once at the user level
claude plugin marketplace add jmclaughlin724/code-map
claude plugin install --scope user codemap@code-map

# Or --scope project (shared in git) / --scope local (this repo only)
# Or load a local checkout directly: claude --plugin-dir /path/to/code-map
```

#### OpenAI Codex

```bash
# Install via Codex plugin marketplace
codex plugin marketplace add jmclaughlin724/code-map
codex plugin add codemap@code-map

# Or register standalone stdio MCP server
codex mcp add codemap -- codemap mcp
```

#### Google Antigravity

```bash
# Validate and install local checkout as an Antigravity plugin
agy plugin validate /path/to/code-map
agy plugin install /path/to/code-map
```

#### Nous Hermes Agent

```bash
# Install as a portable Agent Plugins v1 package
hermes plugins install jmclaughlin724/code-map
hermes plugins enable codemap
```

---

## Configure a repository

`codemap` activates only in git work trees with a `.codemap.toml` (shared with your team) or a gitignored `.codemap/config.toml` (local-only, zero repo footprint):

```bash
codemap init          # writes .codemap.toml to commit with the repo
codemap init --local  # writes gitignored .codemap/config.toml for local-only use
```

## Documentation

Full guides, configuration schemas, benchmark methodology, and multi-agent integration details are in [docs/](docs/index.mdx) and live at <https://jmclaughlin724.github.io/code-map>.
