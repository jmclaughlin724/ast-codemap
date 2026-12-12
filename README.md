<p>
  <a href="https://jmclaughlin724.github.io/ast-codemap">
    <img src="assets/logo.svg" alt="ast-codemap" width="44" height="44" />
  </a>
</p>

# ast-codemap

[![crates.io](https://img.shields.io/crates/v/ast-codemap?style=flat-square&color=F26A1B&labelColor=141414)](https://crates.io/crates/ast-codemap)
[![Docs](https://img.shields.io/badge/docs-live-141414?style=flat-square&labelColor=F26A1B)](https://jmclaughlin724.github.io/ast-codemap/)
[![CI](https://img.shields.io/github/actions/workflow/status/jmclaughlin724/ast-codemap/ci.yml?branch=master&style=flat-square&labelColor=141414)](https://github.com/jmclaughlin724/ast-codemap/actions/workflows/ci.yml)
[![Glama MCP](https://glama.ai/mcp/servers/jmclaughlin724/ast-codemap/badges/score.svg)](https://glama.ai/mcp/servers/jmclaughlin724/ast-codemap)

[Documentation](https://jmclaughlin724.github.io/ast-codemap/) &middot; [AI Setup Prompt](#set-up-with-your-ai-agent) &middot; [Quickstart](#install) &middot; [Benchmarks](#benchmarks) &middot; [Releases](https://github.com/jmclaughlin724/ast-codemap/releases)

**AST import graphs, blast radius, covering tests, `CODEOWNERS`, and git co-changes for AI coding agents.**

`ast-codemap` (`codemap` CLI) indexes **TypeScript, JavaScript, Rust, Python, and Go**, plus `CODEOWNERS` and `.git` history for every other tracked file, into `.codemap/index-v6.sqlite3`, and serves structural context via **lifecycle hooks, read-only MCP tools, a diagnostics LSP server (`codemap lsp`), and a CLI**.

<img alt="Default Grep vs. ast-codemap on facebook/react" src="marketing/assets/gifs/agent-race-react.gif" width="1040" />

---

## Benchmarks

Measured on `facebook/react` and a generated commit-history fixture. The [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks) shows every current figure, read from the generated benchmark data:

<img alt="4-agent headless A/B benchmark race on facebook/react" src="marketing/assets/gifs/four-agent-battle-royale.gif" width="1040" />

<img alt="Benchmark summary card: agent token reduction and finding accuracy, rendered from the benchmark data" src="public/og/benchmarks-card.png" width="1040" />

<details>
<summary><strong>1. Blast radius &amp; covering tests on <code>Pipeline.ts</code></strong></summary>

- **Default search:** A file-name search for `pipeline` test files misses the real covering test suites. `Grep "Pipeline"` lists files that only mention the name and misses the indirect callers that import through `Entrypoint/index.ts` or workspace package exports.
- **`ast-codemap`:** Walks resolved AST and workspace `package.json` edges with pure barrel symbol filtering to return the dependents and covering tests in one compact `PreToolUse` hook context. The benchmarks page grades both, and each default search, against the TypeScript compiler's import graph and each package's own Jest test list.
- **Figures:** The [accuracy table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#itemized-5-task-accuracy-and-noise-breakdown) lists the counts, recall, and timings, and the [payload table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#1-single-call-payload-footprint-bytes--bpe-tokens) lists the bytes and tokens.

</details>

<details>
<summary><strong>2. Architecture hubs via weighted PageRank</strong></summary>

- **Default search:** `Glob "*index*" / "*Entrypoint*"` in `babel-plugin-react-compiler/src` misses most of the files with the most direct importers.
- **`ast-codemap`:** Weighted PageRank ranks the hubs and returns stripped declaration outlines, a small fraction of the tokens in the package's raw source. The [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks#1-single-call-payload-footprint-bytes--bpe-tokens) lists the measured sizes and compares the top-ranked files with the TypeScript import graph.

</details>

<details>
<summary><strong>3. Non-code <code>.sql</code> co-changes &amp; load-time cycles</strong></summary>

- **Git co-changes:** Tracks `.sql`, `.proto`, and config co-changes chronologically via `gix` across `git mv` renames.
- **Load-time cycles &amp; boundaries:** Excludes `import type` statements (and Python `if TYPE_CHECKING:`) from cycle detection while enforcing `.codemap.toml` `[[boundaries]]` after every edit.
- **Figures:** The [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks#itemized-5-task-accuracy-and-noise-breakdown) lists the co-change pairs found against the planted fixture pairs, and the hook timings.

</details>

<details>
<summary><strong>4. Reproduce locally</strong></summary>

```bash
cargo run --release --example agent_vs_codemap
cargo bench --bench codemap
```

</details>

---

## How it works

<img alt="How ast-codemap parses, builds its graph, and delivers context to each agent turn" src="marketing/assets/images/04-ecosystem-architecture.png" width="1040" />

- **Index:** Parses declarations, imports, file embeds (`include_str!`, `sqlx::query_file!`, `//go:embed`), tests, `CODEOWNERS`, and git co-changes into `.codemap/index-v6.sqlite3`.
- **Sync:** `mtime`/size short-circuit skips unchanged files; a single-file edit re-indexes only that file. The [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks#engine-microbenchmarks) lists the cold-index and warm-sync medians.
- **Deliver:** Automatic lifecycle hooks (`SessionStart`, `PreToolUse`, `PostToolUse`, and Antigravity `PostInvocation`), read-only MCP tools, editor import/boundary diagnostics (`codemap lsp`), and a CLI.

---

## Install

### Set up with your AI agent

Expand your coding agent below and click GitHub's copy button in the top-right corner of the prompt block:

<details open>
<summary><img src="public/agents/claude.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Claude Code</strong> — copy setup prompt</summary>

```text
Install and configure `ast-codemap` (https://github.com/jmclaughlin724/ast-codemap) in Claude Code for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `brew` is installed (macOS/Linux): run `brew install jmclaughlin724/tap/ast-codemap`; or if `cargo` is installed: run `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Enable the `ast-codemap` Claude Code plugin at **user-level** scope (install once; lifecycle hooks stay silent in uninitialized repos), unless I asked for project-committed team scope:
   - Run `claude plugin marketplace add jmclaughlin724/ast-codemap && claude plugin install --scope user ast-codemap@ast-codemap`.
   - (Use `--scope project` only if sharing enablement via `.claude/settings.json`, or `--scope local` for this repo privately. If configuring standalone MCP instead of the plugin, run `claude mcp add --scope user --transport stdio ast-codemap -- codemap mcp`.)

3. Activate and verify `ast-codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/ast-codemap/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/codex.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>OpenAI Codex</strong> — copy setup prompt</summary>

```text
Install and configure `ast-codemap` (https://github.com/jmclaughlin724/ast-codemap) in OpenAI Codex for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `brew` is installed (macOS/Linux): run `brew install jmclaughlin724/tap/ast-codemap`; or if `cargo` is installed: run `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Enable the `ast-codemap` OpenAI Codex plugin at **user-level** scope (`~/.codex/` — install once; lifecycle hooks stay silent in uninitialized repos), unless I asked for project-committed team scope:
   - Run `codex plugin marketplace add jmclaughlin724/ast-codemap && codex plugin add ast-codemap@ast-codemap`.
   - (If the Codex plugin CLI is unavailable, register standalone MCP via `codex mcp add ast-codemap -- codemap mcp`. For project-committed team config, declare `[mcp_servers.ast-codemap]` in `.codex/config.toml` and `codemap hook --agent codex` entries in `.codex/hooks.json`.)

3. Activate and verify `ast-codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/ast-codemap/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/antigravity.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Google Antigravity</strong> — copy setup prompt</summary>

```text
Install and configure `ast-codemap` (https://github.com/jmclaughlin724/ast-codemap) in Google Antigravity for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `brew` is installed (macOS/Linux): run `brew install jmclaughlin724/tap/ast-codemap`; or if `cargo` is installed: run `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Install the `ast-codemap` Antigravity plugin into your **user-level** profile (`~/.gemini/config/plugins/` — install once):
   - Clone the newest release tag (https://github.com/jmclaughlin724/ast-codemap/releases/latest names it) with `git clone --depth 1 --branch <tag> https://github.com/jmclaughlin724/ast-codemap.git ~/.local/share/ast-codemap` (remove an older clone first), then run `agy plugin install ~/.local/share/ast-codemap/antigravity/ast-codemap`. A clone of `master` can name a version that has no release binary yet.
   - (If `agy` CLI is not on PATH, register `"ast-codemap": { "command": "codemap", "args": ["mcp"] }` under `"mcpServers"` in `~/.gemini/config/mcp_config.json`. Pass this workspace's path in the `repo` argument when calling `ast-codemap` MCP tools.)

3. Activate and verify `ast-codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/ast-codemap/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/hermes.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Nous Hermes Agent</strong> — copy setup prompt</summary>

```text
Install and configure `ast-codemap` (https://github.com/jmclaughlin724/ast-codemap) in Nous Hermes Agent for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `brew` is installed (macOS/Linux): run `brew install jmclaughlin724/tap/ast-codemap`; or if `cargo` is installed: run `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Install and enable the portable Agent Plugins v1 `ast-codemap` package at the **user level** (`~/.hermes/` — install once):
   - Find the commit of the newest release tag (https://github.com/jmclaughlin724/ast-codemap/releases/latest names the tag; `git ls-remote https://github.com/jmclaughlin724/ast-codemap.git 'refs/tags/<tag>^{}'` prints its commit), then run `hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap --ref <commit> && hermes plugins enable ast-codemap`. Without `--ref`, Hermes installs `master`, which can name a version that has no release binary yet.
   - (Pass this workspace's path in the `repo` argument when calling `ast-codemap` MCP tools.)

3. Activate and verify `ast-codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/ast-codemap/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/mcp.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Other MCP Agents</strong> (Cursor, Windsurf, Cline, Zed, Claude Desktop) — copy setup prompt</summary>

```text
Install and configure `ast-codemap` (https://github.com/jmclaughlin724/ast-codemap) via MCP for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `brew` is installed (macOS/Linux): run `brew install jmclaughlin724/tap/ast-codemap`; or if `cargo` is installed: run `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Register `ast-codemap` as a **user-level** stdio MCP server in your coding agent's MCP configuration (install once; `ast-codemap` activates only in initialized repositories), unless I asked for a project-committed MCP config:
   - Command: `codemap`, Args: `["mcp"]` (for example `{ "mcpServers": { "ast-codemap": { "command": "codemap", "args": ["mcp"] } } }`).
   - Pass this workspace's root path in the `repo` argument when calling `ast-codemap` MCP tools (`repo_map`, `file_context`, `impact`, `symbol_search`, `ownership`, `project_info`, `diagnostics`).

3. Activate and verify `ast-codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/ast-codemap/llms.txt if you need configuration or MCP tool details.
```

</details>

### Manual CLI & plugin install

- **User-level default:** Install the CLI and plugin once globally — hooks stay silent in repos without `.codemap.toml` or `.codemap/config.toml`.
- **Prebuilt binaries:** macOS, Linux, and Windows (`x86_64` & `aarch64`) on [GitHub Releases](https://github.com/jmclaughlin724/ast-codemap/releases) with `SHA256SUMS` (no Rust toolchain required). On Windows, use `install.ps1` + standalone `"command": "codemap"` MCP or Codex `hooks.json` (`commandWindows`); other plugin manifests define only one POSIX `"command"` field upstream (see [Agent integrations](https://jmclaughlin724.github.io/ast-codemap/integrations#verified-missing-native-upstream-capabilities)).
- **MCP directory:** Browse tool schemas on [Glama (`jmclaughlin724/ast-codemap`)](https://glama.ai/mcp/servers/jmclaughlin724/ast-codemap).

```bash
# Homebrew (macOS / Linux)
brew install jmclaughlin724/tap/ast-codemap

# Standalone installer (macOS / Linux)
curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.sh | sh

# Windows PowerShell
# irm https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.ps1 | iex

# Cargo / cargo-binstall
cargo install ast-codemap
# cargo binstall ast-codemap
```

Enable the plugin in your agent:

#### Claude Code

```bash
# Recommended: install once at the user level. The marketplace pins the newest release.
claude plugin marketplace add jmclaughlin724/ast-codemap
claude plugin install --scope user ast-codemap@ast-codemap

# Or --scope project (shared in git) / --scope local (this repo only)
# Or load a local checkout directly: claude --plugin-dir /path/to/ast-codemap/claude/ast-codemap
```

#### OpenAI Codex

```bash
# Install via Codex plugin marketplace, which pins the newest release
codex plugin marketplace add jmclaughlin724/ast-codemap
codex plugin add ast-codemap@ast-codemap

# Or register standalone stdio MCP server
codex mcp add ast-codemap -- codemap mcp
```

#### Google Antigravity

```bash
# Install the Antigravity plugin folder of the newest release tag
TAG=$(git ls-remote --tags --refs --sort=-v:refname https://github.com/jmclaughlin724/ast-codemap.git 'v*' | head -n 1 | cut -d/ -f3)
git clone --depth 1 --branch "$TAG" https://github.com/jmclaughlin724/ast-codemap.git
agy plugin validate ast-codemap/antigravity/ast-codemap --strict
agy plugin install ./ast-codemap/antigravity/ast-codemap
```

#### Nous Hermes Agent

```bash
# Install the hermes/ast-codemap folder of the newest release as a portable Agent Plugins v1 package
TAG=$(git ls-remote --tags --refs --sort=-v:refname https://github.com/jmclaughlin724/ast-codemap.git 'v*' | head -n 1 | cut -d/ -f3)
COMMIT=$(git ls-remote https://github.com/jmclaughlin724/ast-codemap.git "refs/tags/$TAG^{}" | cut -f1)
hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap --ref "$COMMIT"
hermes plugins enable ast-codemap
```

---

## Configure a repository

`ast-codemap` activates only in git work trees with a `.codemap.toml` (shared with your team) or a gitignored `.codemap/config.toml` (local-only, zero repo footprint):

```bash
codemap init          # writes .codemap.toml to commit with the repo
codemap init --local  # writes gitignored .codemap/config.toml for local-only use
```

## Documentation

Full guides, configuration schemas, benchmark methodology, and multi-agent integration details are in [docs/](docs/index.mdx) and live at <https://jmclaughlin724.github.io/ast-codemap>.

---

mcp-name: io.github.jmclaughlin724/ast-codemap
