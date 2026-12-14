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

[Documentation](https://jmclaughlin724.github.io/ast-codemap/) &middot; [How it works](#how-it-works) &middot; [Install](#install) &middot; [Benchmarks](#measured-on-facebookreact) &middot; [Releases](https://github.com/jmclaughlin724/ast-codemap/releases)

**Your coding agent sees every caller, test, and owner before it edits a file.**

`ast-codemap` (`codemap` CLI) is a single local Rust binary with no background daemon and no cloud service. Inside any git repository you opt in, it parses **TypeScript, JavaScript, Rust, Python, and Go** imports, tests, `CODEOWNERS`, and git commit history into one local SQLite database (`.codemap/index-v8.sqlite3`). It serves that dependency graph to AI coding agents through automatic lifecycle hooks, read-only Model Context Protocol (MCP) tools, a diagnostics Language Server Protocol (LSP) server (`codemap lsp`), and a CLI.

<img alt="Default Grep vs. ast-codemap on facebook/react" src="marketing/assets/gifs/agent-race-react.gif" width="1040" />

## How it works

Every command, hook, and tool call updates only changed files (`41.2 ms` median on unchanged `facebook/react`, 4,588 files) before querying SQLite.

<img alt="How ast-codemap parses, builds its graph, and delivers context to each agent turn" src="marketing/assets/images/04-ecosystem-architecture.png" width="1040" />

### One coding session in four steps

1. **Opt in per repository:** Install the CLI and plugin once globally, then run `codemap init --local` (gitignored) or `codemap init` (committed `.codemap.toml`) inside a repo. In uninitialized repos, hooks exit silently.
2. **Start a session (`SessionStart`):** `codemap` syncs changed files, ranks core modules by import authority (weighted PageRank), and briefs your agent on branch state, package scripts, top hubs, and existing diagnostics. Git history syncs asynchronously so startup never blocks.
3. **Inspect blast radius before editing (`PreToolUse`):** Before the first edit of a file, `codemap` injects its direct and transitive dependents, covering test suites, `CODEOWNERS`, primary author, and co-changing non-code files (such as `.sql` migrations or configs).
4. **Catch breaks after editing (`PostToolUse` / `codemap lsp`):** After an edit, `codemap` re-parses only the changed file and reports any broken internal imports or `.codemap.toml` boundary violations that the edit introduced.

### Four ways to query the same graph

| Surface                             | When it runs                                     | What it gives you                                                                                                                |
| ----------------------------------- | ------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------- |
| **Lifecycle hooks**                 | Automatic in Claude Code, Codex, and Antigravity | Session briefing on start, blast radius and tests before edits, import and boundary checks after edits                           |
| **MCP server (`codemap mcp`)**      | On demand over stdio in any MCP client           | 7 read-only structured tools (`repo_map`, `file_context`, `impact`, `symbol_search`, `ownership`, `diagnostics`, `project_info`) |
| **Language server (`codemap lsp`)** | On file open and save in your editor             | Inline error diagnostics for unresolved internal imports and `.codemap.toml` layer rules alongside your type-checking LSP        |
| **CLI (`codemap`)**                 | Terminal and CI pull-request checks              | Same queries in text or `--json` (matching the MCP output schemas)                                                               |

## When to use `ast-codemap`, an LSP, or Grep

`ast-codemap` focuses on repository-wide structure and change impact, complementing your language server and text search.

| Question                                                                            | Best tool                                                       | Why                                                                                                                                              |
| ----------------------------------------------------------------------------------- | --------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| Where do I start in an unfamiliar repo or package?                                  | **`ast-codemap`** (`repo_map`)                                  | Ranks architectural hubs by weighted PageRank and returns compact declaration outlines.                                                          |
| What breaks if I edit this file or branch, and which tests cover it?                | **`ast-codemap`** (`file_context`, `impact`)                    | Traces direct and multi-hop Abstract Syntax Tree (AST) imports through barrels and workspaces, covering tests, `CODEOWNERS`, and git co-changes. |
| Are there load-time import cycles, boundary violations, or broken internal imports? | **`ast-codemap`** (`diagnostics`, `PostToolUse`, `codemap lsp`) | Checks cycles, `.codemap.toml` `[[boundaries]]`, and internal imports across the repo or on every edit and save.                                 |
| Where is a symbol called, or are there compiler type errors?                        | **Your language's LSP**                                         | Language servers own full type checking, go-to-definition, and exact semantic references.                                                        |
| Where does a literal string, error message, or comment appear?                      | **`Grep` / `Read`**                                             | Direct text search and full file reads stay best for implementation details.                                                                     |

## Install

### Set up with your AI agent

Expand your coding agent below and click GitHub's copy button in the top-right corner of the prompt block:

<details open>
<summary><img src="public/agents/claude.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Claude Code</strong>: copy setup prompt</summary>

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
<summary><img src="public/agents/codex.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>OpenAI Codex</strong>: copy setup prompt</summary>

```text
Install and configure `ast-codemap` (https://github.com/jmclaughlin724/ast-codemap) in OpenAI Codex for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `brew` is installed (macOS/Linux): run `brew install jmclaughlin724/tap/ast-codemap`; or if `cargo` is installed: run `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Enable the `ast-codemap` OpenAI Codex plugin at **user-level** scope (`~/.codex/`, install once; lifecycle hooks stay silent in uninitialized repos), unless I asked for project-committed team scope:
   - Run `codex plugin marketplace add jmclaughlin724/ast-codemap && codex plugin add ast-codemap@ast-codemap`.
   - (If the Codex plugin CLI is unavailable, register standalone MCP via `codex mcp add ast-codemap -- codemap mcp`. For project-committed team config, declare `[mcp_servers.ast-codemap]` in `.codex/config.toml` and `codemap hook --agent codex` entries in `.codex/hooks.json`.)

3. Activate and verify `ast-codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/ast-codemap/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/antigravity.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Google Antigravity</strong>: copy setup prompt</summary>

```text
Install and configure `ast-codemap` (https://github.com/jmclaughlin724/ast-codemap) in Google Antigravity for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `brew` is installed (macOS/Linux): run `brew install jmclaughlin724/tap/ast-codemap`; or if `cargo` is installed: run `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Install the `ast-codemap` Antigravity plugin into your **user-level** profile (`~/.gemini/config/plugins/`, install once):
   - Clone the repository with `git clone --depth 1 https://github.com/jmclaughlin724/ast-codemap.git ~/.local/share/ast-codemap` (remove an older clone first), then run `agy plugin validate ~/.local/share/ast-codemap/antigravity/ast-codemap --strict && agy plugin install ~/.local/share/ast-codemap/antigravity/ast-codemap`.
   - (If `agy` CLI is not on PATH, register `"ast-codemap": { "command": "codemap", "args": ["mcp"] }` under `"mcpServers"` in `~/.gemini/config/mcp_config.json`. Pass this workspace's path in the `repo` argument when calling `ast-codemap` MCP tools.)

3. Activate and verify `ast-codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/ast-codemap/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/hermes.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Nous Hermes Agent</strong>: copy setup prompt</summary>

```text
Install and configure `ast-codemap` (https://github.com/jmclaughlin724/ast-codemap) in Nous Hermes Agent for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - If `brew` is installed (macOS/Linux): run `brew install jmclaughlin724/tap/ast-codemap`; or if `cargo` is installed: run `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, or `aarch64-pc-windows-msvc`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin` (or `%USERPROFILE%\.local\bin` on Windows).

2. Install and enable the portable Agent Plugins v1 `ast-codemap` package at the **user level** (`~/.hermes/`, install once):
   - Run `hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap && hermes plugins enable ast-codemap`.
   - (Pass this workspace's path in the `repo` argument when calling `ast-codemap` MCP tools.)

3. Activate and verify `ast-codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/ast-codemap/llms.txt if you need configuration or MCP tool details.
```

</details>

<details>
<summary><img src="public/agents/mcp.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Other MCP Agents</strong> (Cursor, Windsurf, Cline, Zed, Claude Desktop): copy setup prompt</summary>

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

### Manual CLI and plugin install

Install the CLI and plugin once at the user level. Hooks stay silent in repositories without `.codemap.toml` or `.codemap/config.toml`. Prebuilt binaries for macOS, Linux, and Windows (`x86_64` and `aarch64`) ship on [GitHub Releases](https://github.com/jmclaughlin724/ast-codemap/releases) with `SHA256SUMS` (no Rust toolchain required). On Windows, use `install.ps1` with standalone `"command": "codemap"` MCP or Codex `hooks.json` (`commandWindows`); see [Upstream compatibility](https://jmclaughlin724.github.io/ast-codemap/upstream-compatibility) for single-command plugin limits. Browse tool schemas on [Glama (`jmclaughlin724/ast-codemap`)](https://glama.ai/mcp/servers/jmclaughlin724/ast-codemap).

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
claude plugin marketplace add jmclaughlin724/ast-codemap
claude plugin install --scope user ast-codemap@ast-codemap
```

#### OpenAI Codex

```bash
codex plugin marketplace add jmclaughlin724/ast-codemap
codex plugin add ast-codemap@ast-codemap
```

#### Google Antigravity

```bash
git clone --depth 1 https://github.com/jmclaughlin724/ast-codemap.git
agy plugin validate ast-codemap/antigravity/ast-codemap --strict
agy plugin install ./ast-codemap/antigravity/ast-codemap
```

#### Nous Hermes Agent

```bash
hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap
hermes plugins enable ast-codemap
```

### Opt a repository in

Run one of these commands inside any git work tree:

```bash
codemap init          # writes .codemap.toml to commit with your team
codemap init --local  # writes gitignored .codemap/config.toml for private use
```

## Measured on `facebook/react`

Graded against the TypeScript 6.0.3 compiler import graph, each package's `jest --listTests`, and a 60-commit `.ts` and `.sql` history fixture. Full tables live on the [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks):

- **Blast radius (`Pipeline.ts`):** `160 / 160` transitive dependents (`0` false positives) vs. `12 / 160` with `git grep` (`26` false positives).
- **Covering tests (`Pipeline.ts`):** `19 / 19` Jest suites found vs. `0 / 19` from filename search or `git grep`.
- **Headless 4-agent sessions:** `42.5%` to `65.4%` fewer total session tokens across Claude Code, OpenAI Codex, Google Antigravity, and Nous Hermes Agent.
- **Incremental speed:** `857.7 ms` cold index and `41.2 ms` unchanged resync on `facebook/react` (4,588 indexed files, `10.9 MB` SQLite database).

<img alt="4-agent headless A/B benchmark race on facebook/react" src="marketing/assets/gifs/four-agent-battle-royale.gif" width="1040" />

<img alt="Benchmark summary card: agent token reduction and finding accuracy, rendered from the benchmark data" src="public/og/benchmarks-card.png" width="1040" />

<details>
<summary><strong>1. Blast radius and covering tests on <code>Pipeline.ts</code></strong></summary>

- **Default search:** Searching filenames for `pipeline` test files misses all 19 real covering test suites. `Grep "Pipeline"` lists 26 files that only mention the name and misses 148 indirect callers that import through `Entrypoint/index.ts` or workspace package exports.
- **`ast-codemap`:** Walks resolved AST and workspace `package.json` edges with pure barrel symbol filtering to return all 160 dependents and 19 Jest suites in one `443`-token `PreToolUse` note (`2.0 KB`).
- **Figures:** The [accuracy table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#itemized-5-task-accuracy-and-noise-breakdown) and [payload table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#1-single-call-payload-footprint-bytes--bpe-tokens) publish every count, recall score, byte size, and token figure.

</details>

<details>
<summary><strong>2. Architecture hubs via weighted PageRank</strong></summary>

- **Default search:** Matching `*index*` or `*Entrypoint*` filenames inside `babel-plugin-react-compiler/src` finds `3 / 10` of the files with the most direct importers.
- **`ast-codemap`:** Weighted PageRank puts `7 / 10` top hubs in its first 10 results and returns stripped declaration outlines (`2,434` tokens vs. `378,667` tokens of raw source across 131 files).

</details>

<details>
<summary><strong>3. Non-code <code>.sql</code> co-changes and load-time cycles</strong></summary>

- **Git co-changes:** Reads `.git` directly with `gix` and tracks `.sql`, `.proto`, and config co-changes across `git mv` renames (`6 / 6` planted pairs in `0.23 ms`, `0` false pairs).
- **Load-time cycles and boundaries:** Excludes `import type` statements (and Python `if TYPE_CHECKING:`) from cycle detection while enforcing `.codemap.toml` `[[boundaries]]` after every edit.

</details>

<details>
<summary><strong>4. Reproduce locally</strong></summary>

```bash
cargo run --release --example agent_vs_codemap
cargo bench --bench codemap
```

</details>

## Supported languages

`ast-codemap` indexes mixed-language repositories into one SQLite graph.

| Language                    | Workspaces and manifests                                        | Test detection                                                                  | External tools required |
| --------------------------- | --------------------------------------------------------------- | ------------------------------------------------------------------------------- | ----------------------- |
| **TypeScript / JavaScript** | `package.json` workspaces, `#imports`, `tsconfig.json` `paths`  | AST test calls (`test`, `it`, `describe`, `suite`) and static JSON Jest configs | None                    |
| **Rust**                    | `Cargo.toml` workspaces and crate targets                       | Cargo test targets, `#[test]`, `#[cfg(test)]`, `CARGO_BIN_EXE_`                 | `cargo` on `PATH`       |
| **Python**                  | `pyproject.toml` (PEP 621 `[project]`), `src/` and flat layouts | AST-detected `pytest` and `unittest` definitions                                | None                    |
| **Go**                      | `go.mod` and `go.work` workspaces                               | `*_test.go` convention                                                          | None                    |

Every other tracked file (`.sql`, `.proto`, Markdown, configs) receives `CODEOWNERS`, commit history, and co-change tracking, and links directly to Rust (`include_str!`, `sqlx::query_file*!`) and Go (`//go:embed`) files that embed it.

## Documentation

Read the full guides, configuration schema, architecture internals, and benchmark methodology in the [local docs source](docs/index.mdx) or on the [ast-codemap documentation site](https://jmclaughlin724.github.io/ast-codemap).

mcp-name: io.github.jmclaughlin724/ast-codemap
