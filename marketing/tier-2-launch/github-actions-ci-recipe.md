# Tier 2 Adoption Loop: Turnkey GitHub Actions CI Gate (`codemap diagnostics`)

Committing `.codemap.toml` (`codemap init`) and wiring `codemap diagnostics --json` into GitHub Actions gives teams an immediate, zero-SaaS architectural PR gate — and organically introduces every teammate cloning the repository to `ast-codemap`'s local agent hooks and MCP tools.

---

## 1. Define Architectural Boundaries in `.codemap.toml`

Run `codemap init` at the repository root and declare layer rules:

```toml
[[boundaries]]
name = "domain-no-ui"
from = ["src/domain/**", "src/db/**"]
deny = ["src/ui/**", "src/web/**"]
```

`ast-codemap` checks newly introduced unresolved internal imports and `[[boundaries]]` rules incrementally after each edit (`PostToolUse` and `codemap lsp`), and evaluates load-time import cycles (automatically ignoring TypeScript `import type` and Python `if TYPE_CHECKING:` edges), unresolved internal imports, `CODEOWNERS` syntax errors, recovered `parse_errors`, and `[[boundaries]]` rules in one cold pass in CI (`codemap diagnostics`). The [engine microbenchmarks](https://jmclaughlin724.github.io/ast-codemap/benchmarks#engine-microbenchmarks) list the incremental and cold timings on `grafana/grafana`.

---

## 2. Copy-Paste Workflow (`.github/workflows/codemap.yml`)

```yaml
name: Architecture Diagnostics (ast-codemap)

on:
  pull_request:
  push:
    branches: [main, master]

permissions:
  contents: read

jobs:
  diagnostics:
    name: Check import cycles, boundaries & broken refs
    runs-on: ubuntu-latest
    steps:
      - name: Checkout
        uses: actions/checkout@v4
        with:
          fetch-depth: 0

      - name: Install ast-codemap (SHA-256 verified prebuilt binary)
        run: |
          curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.sh | sh
          echo "$HOME/.local/bin" >> "$GITHUB_PATH"

      - name: Run codemap diagnostics gate
        run: |
          out=$(codemap diagnostics --json)
          echo "$out" | jq .
          echo "$out" | jq -e '
            (.import_cycles | length) == 0 and
            (.boundary_violations | length) == 0 and
            (.unresolved_imports | length) == 0 and
            (.codeowners_errors | length) == 0
          ' > /dev/null
```

---

## 3. Optional PR Impact Summary Step

Want every pull request log to show transitive blast radius, required test suites, and `CODEOWNERS` reviewers for the branch diff? Add one step to the same job:

```yaml
- name: Print branch blast radius & covering tests
  if: github.event_name == 'pull_request'
  run: codemap impact --base "origin/${{ github.base_ref }}"
```
