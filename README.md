# codemap

**Stop letting AI coding agents burn tokens on blind `Glob`/`Grep` guesswork — give them instant, 100%-accurate repo context (blast radius, covering tests, architecture hubs, `CODEOWNERS`, and git co-changes) in one local Rust binary.**

By default, **Claude Code**, **OpenAI Codex**, **Google Antigravity**, and **Nous Hermes Agent** research repositories by guessing filenames (`Glob`), scanning raw text (`Grep`), and reading whole files (`Read`). Text search misses real imports, path aliases (`@/...`), barrel re-exports (`index.ts`), multi-hop tests, and git commit history — burning tens of thousands of tokens while **missing 57–94% of affected files and tests**.

**`codemap`** parses your **TypeScript, JavaScript, Rust, Python, and Go** code plus `.git` history into a local SQLite index, stays fresh in milliseconds, and delivers exact answers automatically via **lifecycle hooks, 7 read-only MCP tools, and a CLI**.

![Animated comparison: Default AI Agent Search vs. codemap on facebook/react](docs/images/agent-vs-codemap-race.svg)

---

## How it works (in plain English)

You don't need a background server, cloud account, or external language plugins. Everything runs locally on your machine in three simple steps:

1. **Builds a local map in under a second** — `codemap` reads your source files, `CODEOWNERS`, and git commit history into a gitignored local file (`.codemap/index-v2.sqlite3`). Instead of storing full code bodies, it saves compact function/type outlines, real import connections, test links, and which files historically change together.
2. **Updates only what changed in milliseconds** — Every time your agent asks a question or edits a file, `codemap` checks file timestamps (~36 ms across 4,584 files in `facebook/react`). Unchanged files are skipped; edited files re-index in ~10 ms.
3. **Delivers answers automatically** — Lifecycle hooks brief your agent when a session starts, warn it before an edit (*who imports this file, which tests cover it, who owns it, and what `.sql`/config files usually change with it*), and check for broken imports or architecture violations right after every edit — alongside 7 read-only MCP tools and a full CLI.

![Animated step-by-step visual explainer showing how codemap builds a local SQLite map and runs across every agent turn](docs/images/how-it-works-explainer.svg)

> **Works alongside LSP:** `codemap` answers repository structure, blast radius, tests, ownership, and commit history. Go-to-definition, symbol references, and compiler type errors still come from your editor or agent's LSP tool.

---

## Default AI Agent Search vs. `codemap`

Instead of guessing from synthetic prompts, we benchmarked how a default agent searches (`Glob` + `Grep` + `Read`) directly against `codemap` on **`facebook/react`** (4,584 source files, pinned at `edae846a9a`) and a 60-commit coupling repository:

![Finding accuracy chart comparing default agent Glob/Grep search vs. codemap](docs/images/chart-accuracy.svg)

![Context payload reduction chart comparing default agent search bytes vs. codemap](docs/images/chart-context-reduction.svg)

![Criterion microbenchmark latencies for codemap on facebook/react](docs/images/chart-latencies.svg)

| Engineering Task | Default Agent (`Glob` / `Grep` / `Read`) | With `codemap` | Accuracy Gain | Context & Turn Gain |
| --- | --- | --- | --- | --- |
| **1. Find everything affected by editing `Pipeline.ts`** *(117 true dependents)* | `Grep "Pipeline"` returns 39–40 files (**32 false alarms**, **110 missed**) → **17.9% precision · 6.0% recall · 9.0% F1** | `codemap impact` / `PreToolUse` hook follows real AST imports → **117 / 117 found · 0 false alarms** (**100% F1**) | **+91.0 pts F1** | **89× smaller** via hook (`915 B` vs `81.6 KB` direct callers; `0` extra turns) |
| **2. Find which tests cover `Pipeline.ts`** *(7 true suites)* | `Glob "*pipeline*test*"` finds **0 / 7** (`0%`). `Grep "Pipeline"` in tests finds **3 / 7** (`42.9%` recall, 1 false positive) | Surfaces all **7 / 7** covering suites including multi-hop tests (**100% precision · 100% recall**) | **+57.1 pts recall** (vs Grep) | Automatic before first edit (**0 manual searches**) |
| **3. Orient in an unfamiliar package** *(`babel-plugin-react-compiler/src`, 131 files / 1.68 MB)* | Heuristic `Glob` (`*index*`, `*Entrypoint*`) hits only **2 / 10** core hubs (**20% recall · 14.8% F1**) | `codemap map --focus` ranks all **10 / 10** real hubs with compact outlines (**100% recall**) | **+80.0 pts recall** | **38× smaller** than package (`44.3 KB` vs `1.68 MB`; `3.9×` smaller than raw top 10) |
| **4. Find where a symbol is defined** *(`Environment` / `lower` in React)* | `Grep` dumps **1,071–1,627 noisy lines** (`140–232 KB`) across 262–301 files (**3.5–4.1% definition precision**) | `codemap symbols` returns **38 / 67 exact declarations** (`11.1–23.0 KB`, **100% precision**) | **+96 pts precision** | **10.1×–12.7× smaller** in **1.1–3.9 ms** |
| **5. Catch hidden non-code co-changes** *(6 `.ts` ↔ `.sql` pairs across 60 commits)* | `Grep` across `.ts` finds **0 / 6** coupled `.sql` migrations (**0% recall**) | `codemap owners` / `file_context` surfaces **6 / 6** pairs (**100% F1**) in **0.6 ms** | **+100 pts F1** | Instant via `gix` history (even across `git mv` renames) |

### Interactive drill-downs

<details>
<summary><strong>1. Why Grep misses 94% of blast radius and 57% of tests on <code>Pipeline.ts</code></strong></summary>

- **What a default agent tries:** Running `Glob "*pipeline*test*"` on `facebook/react` matches two unrelated compiler error fixtures (`error.handle-unexpected-exception-pipeline.*`) and **0 of the 7 real test suites**. Running `Grep "Pipeline"` matches 40 files repo-wide — 32 are comments, docs, or unrelated packages, while **110 real downstream dependents** (and 4 of the 7 covering test suites like `DisjointSet-test.ts`, `CodegenReactiveFunction-test.ts`, `Logger-test.ts`, and `parseConfigPragma-test.ts`) import `Pipeline.ts` indirectly through `Entrypoint/index.ts` without ever mentioning `"Pipeline"` in their text.
- **What `codemap` does:** Follows resolved AST import edges (`tsconfig.json` `paths`, ESM `.js` → `.ts` aliases, and pure barrel symbol filtering) to return all **117 dependents** and all **7 test suites** in a `915 B` automatic pre-edit hook note (or `49.8 ms` in-process / `173.6 ms` CLI).

</details>

<details>
<summary><strong>2. Why filename heuristics miss 80% of real architecture hubs</strong></summary>

- **What a default agent tries:** Looking for `*index*` and `*Entrypoint*` files in `babel-plugin-react-compiler/src` returns 17 files, hitting only **2 of the top 10** most-imported modules (`index.ts`, `HIR/index.ts`). It completely misses the real backbone of the compiler (`HIR/HIR.ts`, `CompilerError.ts`, `Utils/Result.ts`, `HIR/SourceLocation.ts`, `HIR/Environment.ts`, `HIR/Types.ts`, `HIR/visitors.ts`).
- **What `codemap` does:** Runs weighted PageRank over the actual import graph in **7.6 ms** and returns all **10 / 10** core hubs with compact public signatures (`44.3 KB` vs. `1.68 MB` for the package).

</details>

<details>
<summary><strong>3. Catching hidden <code>.sql</code> co-changes, layer violations, and real import cycles</strong></summary>

- **Non-code co-changes:** Database migrations (`.sql`), schemas (`.proto`), and configs rarely share code identifiers with the `.ts`/`.rs`/`.py`/`.go` files that change alongside them. `codemap` tracks commit history chronologically via `gix` (preserving history across `git mv` renames) to flag coupled files automatically.
- **Zero false cycles on types:** `facebook/react` has **1,321 `import type` statements**. Naive text-based cycle checkers treat those as runtime dependencies; `codemap` checks only load-time edges (and ignores Python `if TYPE_CHECKING:` blocks) while enforcing custom `.codemap.toml` `[[boundaries]]` rules in **9.9 ms** right after every edit.

</details>

<details>
<summary><strong>4. Reproduce every benchmark number on your own machine</strong></summary>

```bash
# Head-to-head accuracy, precision/recall/F1, and payload comparison (auto-fetches pinned React commit)
cargo run --release --example agent_vs_codemap

# Full Criterion microbenchmark suite (cold sync, resync, PageRank, CODEOWNERS, hooks, history)
cargo bench --bench codemap
```

</details>

---

## Install

Prebuilt binaries for **macOS (Apple Silicon & Intel)**, **Linux (`x86_64` & `aarch64`)**, and **Windows (`x86_64` & `aarch64`)** are published on [GitHub Releases](https://github.com/jmclaughlin724/code-map/releases) with `SHA256SUMS`. When installed as an agent plugin, `scripts/codemap` (macOS/Linux) and `scripts/codemap.cmd` / `scripts/codemap.ps1` (Windows) automatically download and SHA-256-verify the matching release binary — **no Rust toolchain required** (falling back to `cargo build --release` when developing from source).

To install the standalone `codemap` CLI onto your `PATH` (or grab a binary directly from [Releases](https://github.com/jmclaughlin724/code-map/releases)):

```bash
# Install the `codemap` binary from crates.io
cargo install code-map

# Or install directly from GitHub
cargo install --git https://github.com/jmclaughlin724/code-map
```

Then enable the plugin in your agent of choice:

### Claude Code

```bash
# Install from this repository's marketplace
claude plugin marketplace add jmclaughlin724/code-map
claude plugin install codemap@code-map

# Or load a local checkout directly
claude --plugin-dir /path/to/code-map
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

---

## Configure a repository

`codemap` activates only in git work trees with a `.codemap.toml` (shared with your team) or a gitignored `.codemap/config.toml` (local-only, zero repo footprint):

```bash
codemap init          # writes .codemap.toml to commit with the repo
codemap init --local  # writes gitignored .codemap/config.toml for local-only use
```

## Documentation

Full guides, configuration schemas, benchmark methodology, and multi-agent integration details are in [docs/](docs/index.mdx) and live at <https://jmclaughlin724.github.io/code-map>.
