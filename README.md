<p>
  <a href="https://jmclaughlin724.github.io/ast-codemap">
    <img src="assets/logo.svg" alt="ast-codemap" width="44" height="44" />
  </a>
</p>

# ast-codemap

[![crates.io](https://img.shields.io/crates/v/ast-codemap?style=flat-square&color=F26A1B&labelColor=141414)](https://crates.io/crates/ast-codemap)
[![Docs](https://img.shields.io/badge/docs-live-141414?style=flat-square&labelColor=F26A1B)](https://jmclaughlin724.github.io/ast-codemap/)
[![PR checks](https://github.com/jmclaughlin724/ast-codemap/actions/workflows/ci.yml/badge.svg?event=pull_request)](https://github.com/jmclaughlin724/ast-codemap/actions/workflows/ci.yml)
[![Glama MCP](https://glama.ai/mcp/servers/jmclaughlin724/ast-codemap/badges/score.svg)](https://glama.ai/mcp/servers/jmclaughlin724/ast-codemap)

[Documentation](https://jmclaughlin724.github.io/ast-codemap/) &middot; [What it absorbs](#what-context-ast-codemap-absorbs) &middot; [Agent data map](#data-points-mapped-to-coding-agents) &middot; [Why it stops context rot](#how-it-benefits-agents-and-stops-context-rot) &middot; [Install](#install) &middot; [Benchmarks](#measured-on-grafanagrafana)

**Pre-indexed repository context, mapped straight into your coding agent.**

`ast-codemap` (`codemap` CLI) is a macOS-only Rust + SQLite context engine with no background daemon and no cloud service. Inside any configured Git or non-Git work tree you opt in, it absorbs **TypeScript, JavaScript, Rust, Python, and Go** Abstract Syntax Trees (ASTs), resolved imports and file embeds, test suites, workspace manifests, `CODEOWNERS`, boundary rules, and rename-aware git history into one SQLite database (`.codemap/index-v12.sqlite3`). It maps bounded structural data points directly into AI coding agents through fail-closed lifecycle hooks, 9 Model Context Protocol (MCP) tools, a diagnostics Language Server Protocol (LSP) server (`codemap lsp`), and a CLI, replacing multi-turn grep loops before they pollute the context window.

<img alt="Default Grep vs. ast-codemap on grafana/grafana" src="marketing/assets/gifs/agent-race-grafana.gif" width="1040" />

## What context `ast-codemap` absorbs

When you run `codemap init` (or `codemap init --local`), `ast-codemap` ingests seven classes of repository context into `.codemap/index-v12.sqlite3` and keeps them current with a `mtime`/size + `blake3` incremental sync (`392.7 ms` median on unchanged `grafana/grafana`, 18,472 files; `242.8 ms` on `microsoft/vscode`, 17,365 files, both hyperfine wall-clock medians from the 0.5.3 resource capture):

| Repository source                                               | Signals absorbed into SQLite                                                                                                                                                                                                                                                                                                                                                                                                     |
| --------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Source ASTs and public skeletons** (TS, JS, Rust, Python, Go) | Every top-level and exported declaration (`function`, `method`, `class`, `struct`, `enum`, `union`, `trait`, `interface`, `type`, `namespace`, `variable`, `macro`, `module`, `constant`) with line numbers, stripped declaration skeletons (TypeScript `.d.ts` via `oxc_isolated_declarations`, `impl`/class outlines without bodies), and a SQLite FTS5 trigram symbol index.                                                  |
| **Cross-file imports, workspaces, and embeds**                  | 11 typed edge kinds (`static`, `re_export`, `require`, `python`, `go`, `include`, `type`, `dynamic`, `mod`, `use`, `python_type`), `tsconfig.json` `extends`/`paths`, `package.json` `workspaces`/`exports`/`#imports`, Cargo workspaces (`cargo metadata`), Python flat/`src/`/PEP 420, `go.mod`/`go.work`, pure barrel symbol intersections, and code-to-non-code embeds (`include_str!`, `sqlx::query_file*!`, `//go:embed`). |
| **Test topology**                                               | AST test definitions (`describe`/`it`/`test`/`suite`, `#[test]`/`#[tokio::test]`/`#[cfg(test)]`, `pytest`/`unittest`), static JSON Jest configs (`jest.config.json`, `package.json` `jest`), `CARGO_BIN_EXE_` integration tests, and Go `*_test.go` package tests.                                                                                                                                                               |
| **Manifests, runners, scripts, and git state**                  | Every `package.json`, `Cargo.toml`, `pyproject.toml` (PEP 621), `go.mod`, and `go.work` with its runner (`pnpm`/`npm`/`cargo`/`go`), runnable scripts, entry points (`bin`/`main`/`exports`), and workspace members, plus current branch, `HEAD`, and dirty/untracked files.                                                                                                                                                     |
| **Ownership, noise filters, and layer rules**                   | `CODEOWNERS` (`.github/CODEOWNERS`, `CODEOWNERS`, `docs/CODEOWNERS` with syntax/owner checks), `.gitattributes` (`linguist-generated`/`linguist-vendored`), `.gitignore`/`exclude`, and `.codemap.toml` `[[boundaries]]`.                                                                                                                                                                                                        |
| **Rename-aware git history (`gix`, zero `git` subprocesses)**   | Commit counts (hotspots), `main-dev-by-revs` primary author % (with `.mailmap` and bot filtering), and `code-maat` logical co-change coupling across **all non-ignored tracked files** (`.sql`, `.proto`, `.json`, `.mdx`, configs, and code), preserved across `git mv` renames.                                                                                                                                                |
| **Structural health signals**                                   | Load-time import cycles (Tarjan SCC, excluding `import type` and `if TYPE_CHECKING:`), boundary violations, unresolved internal imports, unparsed files with exact reason (`flow`, `syntax error`), recovered `parse_errors` with line numbers, `CODEOWNERS` errors, re-exports and glob imports (`indirections`), and `index_notes` (shallow clones, broken configs).                                                           |

<img alt="How ast-codemap parses, builds its graph, and delivers context to each agent turn" src="marketing/assets/images/04-ecosystem-architecture.png" width="1040" />

## Data points mapped to coding agents

Every absorbed signal is pre-computed in SQLite and mapped directly into coding agents across two channels: **automatic push hooks** (zero manual tool calls) and **bounded pull queries** (`0.5 ms` to `466 ms` SQLite/graph reads after the incremental check).

### Automatic push via lifecycle hooks (Claude Code, Codex, Antigravity, Hermes)

| Lifecycle event                          | Budget & median latency (`grafana/grafana`, 18,472 files) | Exact data points injected into the agent                                                                                                                                                                                                                                                                                                                                  |
| ---------------------------------------- | --------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`SessionStart`**                       | `<= 2,400` chars · `1,150.0 ms`                           | Indexed file count + unparsed breakdown, branch/`HEAD`/uncommitted files, top hubs by direct importers + weighted PageRank, cycle/boundary/unresolved counts, up to 6 manifests with runner and runnable script names, exact MCP tool signatures, and `watchPaths` registration (with async background git history sync).                                                  |
| **`PreToolUse`** (first edit of a file)  | `<= 10,000` chars · `615.2 ms` first / `5.6 ms` repeat    | Fail-closed pre-write gate (blocking parse errors, boundaries, cycles, duplicate symbols/body clones, `[[single_owner]]`, re-exports, glob imports, JS/TS, Rust and Python indirect imports, JS/TS pass-through wrappers, and dynamic shell writes), plus once-per-session blast radius, covering tests, `CODEOWNERS`, main developer, and coupled files (`.sql`/configs). |
| **`PostToolUse`** / **`PostInvocation`** | `<= 10,000` chars · `48.3 ms` unchanged                   | Silent on clean edits. Reports **only newly introduced** unresolved internal imports, `.codemap.toml` boundary violations, cycles, duplicates, re-exports, or glob imports with exact line numbers, and re-syncs the graph after shell (`Bash`/`run_command`/`terminal`) or third-party MCP writes.                                                                        |

### 9 MCP tools (`codemap mcp`) and the `--json` CLI

There are 8 read-only queries and one stateful lifecycle tool. `hook_evaluate` can replace or clear finding receipts. Inspect the host decision and check `ok` and `diagnostics` on proposals even when transport succeeds.

Check `coverage_complete` and `index_notes` before inferring absence. `truncated` describes a page. Compare `totals` and `omitted`, then pass `next_cursor` as `cursor` (CLI `--cursor`) until null. Restart stale queries. For oversized rows, retry the page with `--max-chars` set to `required_max_chars`.

`check_edits` and `codemap check --stdin-json` accept one entry per normalized path. Set `content` to a string for a write, an empty string for an empty file or null for deletion. Check moves together with all caller changes. The proposal leaves source files untouched.

| Tool / CLI command                    | Structured data points returned (bounded by `max_chars`)                                                                                                                                                                                                                                                                                  |
| ------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `repo_map` / `codemap map`            | Weighted PageRank-ranked files (filtered to `focus` when given), `importers`, `transitive_dependents`, `entry_point`, stripped declaration `skeleton`, and health counts.                                                                                                                                                                 |
| `file_context` / `codemap context`    | One file's resolved imports, external packages, unresolved imports, direct and transitive dependents, covering `tests`, `codeowners`, `main_developer`, `revisions`, `co_changes`, and AST `symbols`.                                                                                                                                     |
| `impact` / `codemap impact`           | Exact `direct_dependents` and `total_dependents`, depth-grouped dependent paths, `total_tests` + covering `tests`, and deduplicated `CODEOWNERS` `reviewers` for any file list or `--base <branch>` diff.                                                                                                                                 |
| `symbol_search` / `codemap symbols`   | Pure AST declarations (`name`, `kind`, `path`, `line`, `exported`, `generated`, `signature`) via FTS5 trigram index, excluding imports, comments, and call sites.                                                                                                                                                                         |
| `ownership` / `codemap owners`        | Commit hotspots (`revisions`, `codeowners`, `main_developer` %) and `code-maat` logically coupled pairs (`degree` %, `shared_revisions`, `average_revisions`) across code and non-code files.                                                                                                                                             |
| `diagnostics` / `codemap diagnostics` | `import_cycles`, `boundary_violations`, `unresolved_imports`, `unparsed_files`, `parse_errors`, `codeowners_errors`, `indirections`, `indirect_imports`, `pass_through_wrappers`, and `index_notes`.                                                                                                                                      |
| `project_info` / `codemap project`    | Live `git` state (`branch`, `head`, `changed_files`), per-language + non-code file counts, and every manifest's `ecosystem`, `runner`, `scripts`, `entry_points`, and workspace `members`.                                                                                                                                                |
| `check_edits` / `codemap check`       | Fail-closed multi-file pre-write and working-tree validation (parse errors, boundaries, cycles, unresolved imports, duplicate symbols/body clones, `[[single_owner]]`, re-exports, glob imports, JS/TS, Rust and Python indirect imports, JS/TS pass-through wrappers) returning standard LSP `Diagnostic` objects with canonical owners. |
| `hook_evaluate`                       | Resident MCP lifecycle hook evaluator used by Claude Code and Codex `type: "mcp_tool"` hooks with warm cached AST/tree-sitter extractors.                                                                                                                                                                                                 |

Editors can also attach **`codemap lsp`** over stdio to display the same unresolved internal import and `.codemap.toml` boundary diagnostics on open and save alongside your language's type-checking LSP.

## How it benefits agents and stops context rot

Default coding agents explore codebases by chaining `Glob`, `Grep`, and full-file `Read` calls. Those multi-turn search loops fail in two ways at once: text matching misses indirect callers behind `index.ts` barrels and workspace packages, and every noisy grep dump and dead-end file read stays pinned in conversation history across every remaining turn, driving **token waste, turn friction, and context rot** (attention dilution as irrelevant text crowds out task state).

`ast-codemap` fixes those failure modes directly inside the engine:

1. **Turns 1–N start oriented without exploratory churn:** `SessionStart` hands the agent branch state, dirty files, runnable scripts, core hubs, and existing diagnostics before the first tool call. On `grafana/grafana`, Claude Code dropped from **64 turns to 9 turns**, **471,324 to 161,078 total tokens (−65.8%)**, and **225.8 s to 51.1 s (4.4× faster)**. Across all three benchmarked agents (Claude Code, Google Antigravity, and Nous Hermes Agent), total session tokens dropped **61.8% to 65.8%** and wall-clock time sped up **1.7× to 4.4×**, with Antigravity and Hermes both climbing from **86.7% to 100.0%** average oracle recall.
2. **27.1× to 436× smaller context payloads with higher precision:** Stripped declaration skeletons and pure AST lookups replace raw source dumps and comment/call-site noise. On `grafana/grafana`, `repo_map` returns **`2,359` tokens (`9.3 KB`)** instead of **`1,029,115` tokens (`4.44 MB`)** across 1,013 files in `public/app/features/alerting/unified` (**436× smaller**); `symbol_search` returns **`541` tokens (19 `TemplateSrv` declarations)** instead of **`14,675` tokens (523 grep lines, 27.1× smaller)**; `PreToolUse` injects **`651` tokens (`2.4 KB`)** instead of **`17,764` tokens (`70.4 KB`)** of grep output (**27.3× smaller**) while finding **`57 / 57` transitive dependents** (vs. `16 / 57` with `git grep` and `63` false positives) and **`29 / 29` Jest suites** (vs. `1 / 29` by filename / `4 / 29` via scoped grep).
3. **Hard `max_chars` budgets and proportional trimming stop context blowouts:** Every hook (`2,400` / `10,000` chars) and MCP tool (`10,000`–`25,000` chars) trims its largest list first and cuts oversized skeletons at line boundaries so one high-fan-in module never overflows the window or spills to disk.
4. **Once-per-session dedup, delta-only guards, and generated-file exclusion block repeat noise:** `hook_seen` injects a file's pre-edit context once per session (`5.6 ms` silent fast path on repeat edits); `PostToolUse` stays silent on clean edits and flags only errors introduced by that edit; `.gitattributes` (`linguist-generated`/`linguist-vendored`) keeps generated stubs linked in the graph while hiding them from `repo_map` skeletons and `SessionStart` hubs.
5. **Fresh graph on every turn eliminates stale-snapshot rework:** Each query runs a `mtime`/size + `blake3` check (`392.7 ms` on unchanged Grafana, `242.8 ms` on VS Code), `watchPaths` refreshes on branch switches and manifest/`tsconfig` edits, and pre-edit notes warn about coupled `.sql` or config files before the agent leaves them behind.

## When to use `ast-codemap`, an LSP, or Grep

`ast-codemap` owns repository-wide structure, blast radius, ownership, and coupling, complementing your language server and literal text search.

| Question                                                                            | Best tool                                                       | Why                                                                                                                           |
| ----------------------------------------------------------------------------------- | --------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| Where do I start in an unfamiliar repo or package?                                  | **`ast-codemap`** (`repo_map`, `project_info`)                  | Ranks hubs by weighted PageRank, strips bodies to declaration skeletons, and lists manifests and scripts in one bounded call. |
| What breaks if I edit this file or branch, and which tests cover it?                | **`ast-codemap`** (`file_context`, `impact`)                    | Traces direct and multi-hop AST imports through barrels and workspaces, covering tests, `CODEOWNERS`, and git co-changes.     |
| Are there load-time import cycles, boundary violations, or broken internal imports? | **`ast-codemap`** (`diagnostics`, `PostToolUse`, `codemap lsp`) | Checks cycles, `.codemap.toml` `[[boundaries]]`, and internal imports across the repo or on every edit and save.              |
| Where is a symbol called, or are there compiler type errors?                        | **Your language's LSP**                                         | Language servers own full type checking, go-to-definition, and exact semantic references.                                     |
| Where does a literal string, error message, or comment appear?                      | **`Grep` / `Read`**                                             | Direct text search and full file reads stay best for implementation details.                                                  |

## Install

### Set up with your AI agent

Expand your coding agent below and click GitHub's copy button in the top-right corner of the prompt block:

<details open>
<summary><img src="public/agents/claude.svg" alt="" width="18" height="18" align="center" />&nbsp; <strong>Claude Code</strong>: copy setup prompt</summary>

```text
Install and configure `ast-codemap` (https://github.com/jmclaughlin724/ast-codemap) in Claude Code for this repository:

1. Install the `codemap` CLI onto PATH at the user level if `codemap --version` is not already available:
   - On macOS, run `brew tap jmclaughlin724/ast-codemap https://github.com/jmclaughlin724/ast-codemap && brew install jmclaughlin724/ast-codemap/ast-codemap` or `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin` or `x86_64-apple-darwin`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin`.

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
   - On macOS, run `brew tap jmclaughlin724/ast-codemap https://github.com/jmclaughlin724/ast-codemap && brew install jmclaughlin724/ast-codemap/ast-codemap` or `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin` or `x86_64-apple-darwin`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin`.

2. Enable the `ast-codemap` OpenAI Codex plugin at **user-level** scope (`~/.codex/`, install once; lifecycle hooks stay silent in uninitialized repos), unless I asked for project-committed team scope:
   - Run `codex plugin marketplace add jmclaughlin724/ast-codemap && codex plugin add ast-codemap@ast-codemap`.
   - The plugin includes its lifecycle hooks. If the plugin CLI is unavailable, register standalone MCP with `codex mcp add ast-codemap -- codemap mcp` and follow the standalone hook example in `docs/integrations.mdx`. For a shared MCP configuration, declare `[mcp_servers.ast-codemap]` in the team's `.codex/config.toml`.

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
   - On macOS, run `brew tap jmclaughlin724/ast-codemap https://github.com/jmclaughlin724/ast-codemap && brew install jmclaughlin724/ast-codemap/ast-codemap` or `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin` or `x86_64-apple-darwin`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin`.

2. Install the `ast-codemap` Antigravity plugin into your **user-level** profile (`~/.gemini/config/plugins/`, install once):
   - Clone the repository with `git clone --depth 1 --branch v0.5.7 https://github.com/jmclaughlin724/ast-codemap.git ~/.local/share/ast-codemap` (remove an older clone first), then run `agy plugin validate ~/.local/share/ast-codemap/antigravity/ast-codemap --strict && agy plugin install ~/.local/share/ast-codemap/antigravity/ast-codemap`.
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
   - On macOS, run `brew tap jmclaughlin724/ast-codemap https://github.com/jmclaughlin724/ast-codemap && brew install jmclaughlin724/ast-codemap/ast-codemap` or `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin` or `x86_64-apple-darwin`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin`.

2. Install and enable the native unified Hermes v2 `ast-codemap` plugin at the **user level** (`~/.hermes/`, install once — registers 8 native `codemap_*` tools, 7 lifecycle hooks, 2 middleware stages, and a Desktop pane/chip):
   - Run `hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap --ref "$(git ls-remote https://github.com/jmclaughlin724/ast-codemap refs/tags/v0.5.7 | cut -f1)" && hermes plugins enable ast-codemap`.
   - Validate with `hermes plugins validate ~/.hermes/plugins/ast-codemap` (workspace targeting resolves automatically via `CODEMAP_PROJECT_DIR` or the active `cwd`).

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
   - On macOS, run `brew tap jmclaughlin724/ast-codemap https://github.com/jmclaughlin724/ast-codemap && brew install jmclaughlin724/ast-codemap/ast-codemap` or `cargo install ast-codemap`.
   - Otherwise, download and SHA-256-verify the matching prebuilt archive (`aarch64-apple-darwin` or `x86_64-apple-darwin`) against `SHA256SUMS` from https://github.com/jmclaughlin724/ast-codemap/releases/latest into `~/.local/bin`.

2. Register `ast-codemap` as a **user-level** stdio MCP server in your coding agent's MCP configuration (install once; `ast-codemap` activates only in initialized repositories), unless I asked for a project-committed MCP config:
   - Command: `codemap`, Args: `["mcp"]` (for example `{ "mcpServers": { "ast-codemap": { "command": "codemap", "args": ["mcp"] } } }`).
   - Pass this workspace's root path in the `repo` argument when calling `ast-codemap` MCP tools (`repo_map`, `file_context`, `impact`, `symbol_search`, `ownership`, `project_info`, `diagnostics`, `check_edits`).

3. Activate and verify `ast-codemap` in this git project:
   - If neither `.codemap.toml` nor `.codemap/config.toml` exists at the repository root, ask whether to create a team-shared `.codemap.toml` (`codemap init`) or a personal gitignored config (`codemap init --local`; default to `--local` if running non-interactively).
   - Run `codemap index --full`, `codemap map`, and `codemap diagnostics` to build the index and confirm setup succeeded.
   - Reference https://jmclaughlin724.github.io/ast-codemap/llms.txt if you need configuration or MCP tool details.
```

</details>

### Manual CLI and plugin install

Install the CLI and plugin once at the user level. Hooks stay silent in repositories without `.codemap.toml` or `.codemap/config.toml`. Prebuilt binaries for Apple Silicon and Intel Macs ship on [GitHub Releases](https://github.com/jmclaughlin724/ast-codemap/releases) with `SHA256SUMS` (no Rust toolchain required). Browse tool schemas on [Glama (`jmclaughlin724/ast-codemap`)](https://glama.ai/mcp/servers/jmclaughlin724/ast-codemap).

```bash
# Homebrew (macOS)
brew tap jmclaughlin724/ast-codemap https://github.com/jmclaughlin724/ast-codemap
brew install jmclaughlin724/ast-codemap/ast-codemap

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
git clone --depth 1 --branch v0.5.7 https://github.com/jmclaughlin724/ast-codemap.git
agy plugin validate ast-codemap/antigravity/ast-codemap --strict
agy plugin install ./ast-codemap/antigravity/ast-codemap
```

#### Nous Hermes Agent

```bash
hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap --ref "$(git ls-remote https://github.com/jmclaughlin724/ast-codemap refs/tags/v0.5.7 | cut -f1)"
hermes plugins enable ast-codemap
```

### Opt a repository in

Run one of these commands inside any configured Git or non-Git work tree:

```bash
codemap init          # writes .codemap.toml to commit with your team
codemap init --local  # writes gitignored .codemap/config.toml for private use
```

## Measured on `grafana/grafana`

Graded against the TypeScript 7.1.1-rc (`tsrs 7.1.0-rc.4`) compiler import graph, `jest --listTests`, scaling runs through `microsoft/vscode` (`17,365` source files), and a 60-commit `.ts` and `.sql` history fixture. Full tables live on the [benchmarks page](https://jmclaughlin724.github.io/ast-codemap/benchmarks).

<img alt="3-agent headless A/B benchmark race on grafana/grafana" src="marketing/assets/gifs/agent-battle-royale.gif" width="1040" />

<img alt="Benchmark summary card: agent token reduction and finding accuracy, rendered from the benchmark data" src="public/og/benchmarks-card.png" width="1040" />

<details>
<summary><strong>1. Blast radius and covering tests on <code>FolderPath.tsx</code></strong></summary>

- **Default search:** Searching filenames for `folderpath` test files finds only `1 / 29` real covering Jest suites (`4 / 29` via scoped `git grep`). Repo-wide `Grep "FolderPath"` returns `63` false-positive files (mostly Go/provisioning files that share the substring) and misses `41` indirect callers importing through intermediate views, components, and routes.
- **`ast-codemap`:** Walks resolved AST, `tsconfig.json` `paths`/`baseUrl`, and workspace `package.json` edges with pure barrel symbol filtering to return all `57 / 57` dependents (`0` false positives) and `29 / 29` Jest suites in one `651`-token `PreToolUse` note (`2.4 KB`).
- **Figures:** The [accuracy table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#itemized-5-task-accuracy-and-noise-breakdown) and [payload table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#1-single-call-payload-footprint-bytes--bpe-tokens) publish every count, recall score, byte size, and token figure.

</details>

<details>
<summary><strong>2. Architecture hubs via weighted PageRank</strong></summary>

- **Default search:** Matching `*index*` or `*Entrypoint*` filenames inside `public/app/features/alerting/unified` finds `0 / 10` of the files with the most direct importers.
- **`ast-codemap`:** Weighted PageRank puts `9 / 10` top hubs in its first 10 results and returns stripped declaration outlines (`2,359` tokens vs. `1,029,115` tokens of raw source across 1,013 files).

</details>

<details>
<summary><strong>3. Non-code <code>.sql</code> co-changes and load-time cycles</strong></summary>

- **Git co-changes:** Reads `.git` directly with `gix` and tracks `.sql`, `.proto`, and config co-changes across `git mv` renames (`6 / 6` planted pairs in `0.53 ms`, `0` false pairs).
- **Load-time cycles and boundaries:** Excludes `import type` statements (and Python `if TYPE_CHECKING:`) from cycle detection while enforcing `.codemap.toml` `[[boundaries]]` after every edit.

</details>

<details>
<summary><strong>4. Reproduce the Rust measurements locally</strong></summary>

Run Criterion first. The example reads its samples and writes `docs/_generated/visual-widgets.json`. These commands do not rerun the independent accuracy or headless agent benchmarks.

```bash
cargo bench --bench codemap
cargo run --release --example agent_vs_codemap
```

</details>

## Supported languages

`ast-codemap` indexes mixed-language repositories into one SQLite graph.

| Language                    | Workspaces and manifests                                        | Test detection                                                                  | External tools required              |
| --------------------------- | --------------------------------------------------------------- | ------------------------------------------------------------------------------- | ------------------------------------ |
| **TypeScript / JavaScript** | `package.json` workspaces, `#imports`, `tsconfig.json` `paths`  | AST test calls (`test`, `it`, `describe`, `suite`) and static JSON Jest configs | None                                 |
| **Rust**                    | `Cargo.toml` workspaces and crate targets                       | Cargo test targets, `#[test]`, `#[cfg(test)]`, `CARGO_BIN_EXE_`                 | `cargo` on `PATH`                    |
| **Python**                  | `pyproject.toml` (PEP 621 `[project]`), `src/` and flat layouts | AST-detected `pytest` and `unittest` definitions                                | None                                 |
| **Go**                      | `go.mod` and `go.work` workspaces                               | `*_test.go` convention                                                          | `go` on `PATH` when `go.work` exists |

Every other tracked file (`.sql`, `.proto`, Markdown, configs) receives `CODEOWNERS`, commit history, and co-change tracking, and links directly to Rust (`include_str!`, `sqlx::query_file*!`) and Go (`//go:embed`) files that embed it.

## Documentation

Read the full guides, configuration schema, architecture internals, and benchmark methodology in the [local docs source](docs/index.mdx) or on the [ast-codemap documentation site](https://jmclaughlin724.github.io/ast-codemap).

## Third-party notices

`unicode-id-start` 1.1.2 includes generated Unicode data. Its [MIT notice](licenses/unicode-id-start-1.1.2/LICENSE-MIT) and [Unicode data and software notice](licenses/unicode-id-start-1.1.2/LICENSE-UNICODE) accompany the source package and macOS archives.

mcp-name: io.github.jmclaughlin724/ast-codemap
