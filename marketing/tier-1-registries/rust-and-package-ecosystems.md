# Tier 1: GitHub Metadata, Oxc & Rust/CLI Awesome Lists

---

## 1. GitHub Repository Settings Checklist

Apply these on `https://github.com/jmclaughlin724/ast-codemap` before launching:

- **About → Description (155 chars):**
  > Local Rust AST import graph, blast radius, covering tests, CODEOWNERS & git co-changes for AI coding agents (Claude Code, Codex, Antigravity, Hermes, MCP).
- **About → Website:**
  > `https://jmclaughlin724.github.io/ast-codemap`
- **About → Topics (12 tags):**
  `mcp`, `mcp-server`, `claude-code`, `codex`, `ai-agents`, `rust`, `ast`, `code-analysis`, `pagerank`, `sqlite`, `codeowners`, `developer-tools`
- **Settings → General → Social preview:**
  Upload [`public/og/github-social-preview.png`](../../public/og/github-social-preview.png) (`1280×640`).

---

## 2. Oxc Ecosystem Showcase (`oxc-project`)

Submit to Oxc's _"Who's using Oxc"_ GitHub Discussion / Discord `#showcase`:

```markdown
**ast-codemap** — https://github.com/jmclaughlin724/ast-codemap

A local Rust + SQLite repository map, MCP server, diagnostics LSP, and lifecycle hook engine for AI coding agents (Claude Code, Codex, Antigravity, Hermes).

**How we use Oxc (`oxc` + `oxc_resolver`):**

- Parallel AST extraction, TypeScript/JS declaration skeleton generation, and `import type` vs. load-time edge separation (type-only edges cleanly filtered from runtime cycles across `grafana/grafana` and `microsoft/vscode`).
- Shared `oxc_resolver` resolution for `tsconfig.json` `paths`, ESM `.js` → `.ts` extension aliases, `package.json` `"exports"` / `"#imports"`, and barrel `index.ts` symbol filtering — including a fallback when `tsconfig.json` `"extends"` references an uninstalled npm preset in fresh checkouts without `node_modules`.
- Historical measurements of cold parallel indexing and unchanged-tree sync on `grafana/grafana` (18,472 AST-indexed files) and `microsoft/vscode` (17,365 AST-indexed files): the [engine microbenchmarks](https://jmclaughlin724.github.io/ast-codemap/benchmarks#engine-microbenchmarks) list the Criterion medians, and the [corpus table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#corpus-anatomy-and-sqlite-footprint) lists the indexed files and resolved import edges.
```

---

## 3. `rust-unofficial/awesome-rust` PR Entry

- **Target File:** `README.md`
- **Target Section:** `### Development tools` (alphabetical)
- **PR Title:** `Add ast-codemap — local AST repo map, impact analysis & MCP server for AI coding agents`
- **Exact Bullet Line:**

```markdown
- [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) — Local Rust + SQLite AST import graph, PageRank repository map, blast-radius analysis, `CODEOWNERS`, and git co-change CLI/MCP server for AI coding agents.
```

---

## 4. `agarrharr/awesome-cli-apps` PR Entry

- **Target File:** `readme.md`
- **Target Section:** `### Development` (alphabetical)
- **PR Title:** `Add ast-codemap CLI`
- **Exact Bullet Line:**

```markdown
- [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) - Fast local Rust CLI & MCP server for AST import graphs, PageRank repo maps, transitive blast radius, covering tests, architectural boundaries, and git co-change coupling.
```
