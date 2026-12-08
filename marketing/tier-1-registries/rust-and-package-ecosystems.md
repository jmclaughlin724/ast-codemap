# Tier 1: GitHub Metadata, Homebrew Tap, Oxc & Rust/CLI Awesome Lists

---

## 1. GitHub Repository Settings Checklist

Apply these on `https://github.com/jmclaughlin724/ast-codemap` before launching:

- **About → Description (154 chars):**
  > Local Rust AST import graph, blast radius, covering tests, CODEOWNERS & git co-changes for AI coding agents (Claude Code, Codex, Antigravity, Hermes, MCP).
- **About → Website:**
  > `https://jmclaughlin724.github.io/ast-codemap`
- **About → Topics (12 tags):**
  `mcp`, `mcp-server`, `claude-code`, `codex`, `ai-agents`, `rust`, `ast`, `code-analysis`, `pagerank`, `sqlite`, `codeowners`, `developer-tools`
- **Settings → General → Social preview:**
  Upload [`public/og/github-social-preview.png`](../../public/og/github-social-preview.png) (`1280×640`).

---

## 2. Homebrew Tap (`jmclaughlin724/homebrew-tap`)

Create a public repository `jmclaughlin724/homebrew-tap` containing `Formula/codemap.rb`, allowing macOS & Linux developers to run:

```bash
brew install jmclaughlin724/tap/codemap
```

### Generate Live SHA-256 Values from Release `v0.3.0`

```bash
curl -fsSL https://github.com/jmclaughlin724/ast-codemap/releases/download/v0.3.0/SHA256SUMS
```

### `Formula/codemap.rb` Template

```ruby
class Codemap < Formula
  desc "Local Rust AST import graph, blast radius, tests, CODEOWNERS & git co-changes for AI agents"
  homepage "https://jmclaughlin724.github.io/ast-codemap"
  version "0.3.0"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v#{version}/codemap-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_AARCH64_APPLE_DARWIN_SHA256"
    else
      url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v#{version}/codemap-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_X86_64_APPLE_DARWIN_SHA256"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v#{version}/codemap-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_AARCH64_UNKNOWN_LINUX_GNU_SHA256"
    else
      url "https://github.com/jmclaughlin724/ast-codemap/releases/download/v#{version}/codemap-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_X86_64_UNKNOWN_LINUX_GNU_SHA256"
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

Submit to Oxc's *"Who's using Oxc"* GitHub Discussion / Discord `#showcase`:

```markdown
**ast-codemap** — https://github.com/jmclaughlin724/ast-codemap

A local Rust + SQLite v3 repository map, MCP server, and lifecycle hook engine for AI coding agents (Claude Code, Codex, Antigravity, Hermes).

**How we use Oxc (`oxc` + `oxc_resolver`):**
- Parallel AST extraction, TypeScript/JS declaration skeleton generation, and `import type` vs. load-time edge separation (`1,321` `import type` edges cleanly filtered from runtime cycles on `facebook/react`).
- Shared `oxc_resolver` resolution for `tsconfig.json` `paths`, ESM `.js` → `.ts` extension aliases, `package.json` `"exports"` / `"#imports"`, and barrel `index.ts` symbol filtering — including a fallback when `tsconfig.json` `"extends"` references an uninstalled npm preset in fresh checkouts without `node_modules`.
- Cold parallel index of `facebook/react` (4,584 AST files, 8,380 resolved edges): **868 ms** on Apple M4 Max (~5,280 files/s); incremental `stat` sync: **36.4 ms**.
```

---

## 4. `rust-unofficial/awesome-rust` PR Entry

- **Target File:** `README.md`
- **Target Section:** `### Development tools` (alphabetical)
- **PR Title:** `Add ast-codemap — local AST repo map, impact analysis & MCP server for AI coding agents`
- **Exact Bullet Line:**

```markdown
* [ast-codemap](https://github.com/jmclaughlin724/ast-codemap) — Local Rust + SQLite AST import graph, PageRank repository map, blast-radius analysis, `CODEOWNERS`, and git co-change CLI/MCP server for AI coding agents.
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
