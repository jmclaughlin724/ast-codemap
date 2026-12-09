# Tier 1: GitHub Metadata, Homebrew Tap, Oxc & Rust/CLI Awesome Lists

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

## 2. Homebrew Tap (`jmclaughlin724/homebrew-tap`)

Create a public repository `jmclaughlin724/homebrew-tap` containing `Formula/ast-codemap.rb` (and symlink `Aliases/codemap -> ../Formula/ast-codemap.rb`), allowing macOS & Linux developers to run:

```bash
brew install jmclaughlin724/tap/ast-codemap
# Alias also supported: brew install jmclaughlin724/tap/codemap
```

### Generate Live SHA-256 Values from Release `v0.3.1`

```bash
curl -fsSL https://github.com/jmclaughlin724/ast-codemap/releases/download/v0.3.1/SHA256SUMS
```

### `Formula/ast-codemap.rb` (`jmclaughlin724/homebrew-tap`)

```ruby
class AstCodemap < Formula
  desc "Local AST import graph, blast radius, tests, CODEOWNERS & git history for AI"
  homepage "https://jmclaughlin724.github.io/ast-codemap"
  version "0.3.1"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v#{version}/codemap-aarch64-apple-darwin.tar.gz"
      sha256 "e615d61e35fc06619e27d9325706f736476f0ab0358e798ff8e853e7e63c7f30"
    else
      url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v#{version}/codemap-x86_64-apple-darwin.tar.gz"
      sha256 "9967419115b36753c6b48d98bdfcfc661477b07ca4a86c53afa1c5ecf6d8d9bf"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v#{version}/codemap-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "14402f902addc4fd5f83f898d4e78b80c30e074ca61408a92558e5766974592b"
    else
      url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v#{version}/codemap-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "3b15fd7f4ec67507ab11b1d712c314b943e5e7409f062311c2244551edecc544"
    end
  end

  def install
    bin.install "codemap"
  end

  test do
    assert_match "codemap #{version}", shell_output("#{bin}/codemap --version")
  end
end
```

---

## 3. Oxc Ecosystem Showcase (`oxc-project`)

Submit to Oxc's _"Who's using Oxc"_ GitHub Discussion / Discord `#showcase`:

```markdown
**ast-codemap** — https://github.com/jmclaughlin724/ast-codemap

A local Rust + SQLite v3 repository map, MCP server, and lifecycle hook engine for AI coding agents (Claude Code, Codex, Antigravity, Hermes).

**How we use Oxc (`oxc` + `oxc_resolver`):**

- Parallel AST extraction, TypeScript/JS declaration skeleton generation, and `import type` vs. load-time edge separation (type-only edges cleanly filtered from runtime cycles on `facebook/react`).
- Shared `oxc_resolver` resolution for `tsconfig.json` `paths`, ESM `.js` → `.ts` extension aliases, `package.json` `"exports"` / `"#imports"`, and barrel `index.ts` symbol filtering — including a fallback when `tsconfig.json` `"extends"` references an uninstalled npm preset in fresh checkouts without `node_modules`.
- Fast cold parallel indexing and incremental `stat` sync on `facebook/react`: the [engine microbenchmarks](https://jmclaughlin724.github.io/ast-codemap/benchmarks#engine-microbenchmarks) list the Criterion medians, and the [corpus table](https://jmclaughlin724.github.io/ast-codemap/benchmarks#corpus-anatomy-and-sqlite-footprint) lists the indexed files and resolved import edges.
```

---

## 4. `rust-unofficial/awesome-rust` PR Entry

- **Target File:** `README.md`
- **Target Section:** `### Development tools` (alphabetical)
- **PR Title:** `Add ast-codemap — local AST repo map, impact analysis & MCP server for AI coding agents`
- **Exact Bullet Line:**

```markdown
- [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) — Local Rust + SQLite AST import graph, PageRank repository map, blast-radius analysis, `CODEOWNERS`, and git co-change CLI/MCP server for AI coding agents.
```

---

## 5. `agarrharr/awesome-cli-apps` PR Entry

- **Target File:** `readme.md`
- **Target Section:** `### Development` (alphabetical)
- **PR Title:** `Add ast-codemap CLI`
- **Exact Bullet Line:**

```markdown
- [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) - Fast local Rust CLI & MCP server for AST import graphs, PageRank repo maps, transitive blast radius, covering tests, architectural boundaries, and git co-change coupling.
```
