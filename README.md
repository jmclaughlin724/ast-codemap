# codemap

**codemap** is a fast, local repository map for AI coding agents (**Claude Code**, **OpenAI Codex**, **Google Antigravity**, and **Nous Hermes Agent**) and the shell. One Rust binary maintains a SQLite v2 index (`.codemap/index-v2.sqlite3`) of any git work tree and answers the architectural and change-risk questions agents need before editing code:

- **Ranked repository map (`repo_map`)**: Weighted personalized PageRank over the import graph with compact declaration skeletons for **TypeScript, JavaScript, Rust, Python, and Go**.
- **File context & blast radius (`file_context`, `impact`)**: Direct and transitive reverse imports (with pure-barrel symbol filtering and Rust `mod` isolation), covering tests (including inline Rust `#[cfg(test)]`), `CODEOWNERS` reviewers, main developer (`main-dev-by-revs`), and logically coupled files (including non-code `.sql`, `.json`, `.proto`, and `.mdx` files).
- **Structural diagnostics (`diagnostics`)**: Load-time import cycles, `.codemap.toml` architectural `[[boundaries]]` rules, unresolved internal imports, unparsed files (including `@flow`), and `CODEOWNERS` syntax validation.
- **Lifecycle hooks**: Automatic context at session start and incremental sync/diagnostics around file edits, with native wire adapters for Claude Code, Codex, Antigravity, and Hermes.

> **Complements LSP**: codemap answers repository structure, blast radius, tests, ownership, and commit history. Symbol go-to-definition, references, and type errors come from your agent's LSP tool.

## How it works

![codemap architecture and multi-agent pipeline](docs/images/architecture-pipeline.svg)

## Measured speed and context savings

Benchmarked on `facebook/react` (4,584 source files, 18,772 symbols, 6,238 resolved edges) and `code-map` itself:

![codemap measured context savings and Criterion latencies](docs/images/value-and-speed.svg)

## Install

Prebuilt binaries for **macOS (Apple Silicon & Intel)**, **Linux (`x86_64` & `aarch64`)**, and **Windows (`x86_64` & `aarch64`)** are published on [GitHub Releases](https://github.com/jmclaughlin724/code-map/releases) with `SHA256SUMS`. When installed as an agent plugin, `scripts/codemap` (macOS/Linux) and `scripts/codemap.cmd` / `scripts/codemap.ps1` (Windows) automatically download and SHA-256-verify the matching release binary into writable plugin data — **no Rust toolchain required** (falling back to `cargo build --release` when building locally from source).

To install the `codemap` CLI onto your `PATH` from source (or grab a prebuilt archive from Releases):

```bash
cargo install --git https://github.com/jmclaughlin724/code-map
```

Then enable the plugin in your agent of choice:

### Claude Code

```bash
# Direct local plugin checkout
claude --plugin-dir /path/to/code-map

# Or install from this repository's marketplace
claude plugin marketplace add jmclaughlin724/code-map
claude plugin install codemap@code-map
```

### OpenAI Codex

```bash
# Install via Codex plugin marketplace
codex plugin marketplace add jmclaughlin724/code-map
codex plugin add codemap@code-map

# Or register standalone stdio MCP server
codex mcp add codemap -- codemap mcp
```

### Google Antigravity

```bash
# Validate and install local checkout as an Antigravity plugin
agy plugin validate /path/to/code-map
agy plugin install /path/to/code-map
```

### Nous Hermes Agent

```bash
# Install as a portable Agent Plugins v1 package
hermes plugins install jmclaughlin724/code-map
hermes plugins enable codemap
```

## Configure a repository

codemap activates only in git work trees with a `.codemap.toml` (team-committed) or a gitignored `.codemap/config.toml` (local-only):

```bash
codemap init          # writes .codemap.toml to commit with the repo
codemap init --local  # writes gitignored .codemap/config.toml for local-only use
```

## Documentation

Full guides, configuration schemas, benchmark results on `facebook/react`, and multi-agent integration details are published in [docs/](docs/index.mdx) and online at <https://jmclaughlin724.github.io/code-map>.
