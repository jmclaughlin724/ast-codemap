---
paths:
  - "scripts/**"
  - ".github/**"
  - "package.json"
  - "server.json"
  - "plugin.json"
  - "mcp.json"
  - ".claude-plugin/**"
  - ".agents/**"
  - "claude/**"
  - "codex/**"
  - "antigravity/**"
  - "hermes/**"
---

# Release, plugins and workflows

- Each agent installs its own plugin folder: Claude Code `claude/ast-codemap/` (from `.claude-plugin/marketplace.json`), Codex `codex/ast-codemap/` (from `.agents/plugins/marketplace.json`, which Codex reads before the Claude Code file), Antigravity `antigravity/ast-codemap/`, and Hermes `hermes/ast-codemap/` (`hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap`), because a Hermes subdirectory install scans only that folder. Claude Code and Codex copy the plugin folder into their cache, and Claude Code runs `npm install` in a plugin whose root holds `package.json` and a lockfile, so no plugin folder holds the docs site. Check: `cargo test --test cli plugin_manifests_and_versions_are_consistent`.
- The plugin folders hold copies of the launchers, the skill, `mcp.json` and the icons, because an agent rejects a path or symlink that leaves the plugin folder. `release:prepare` writes them from the list in `scripts/release.mts`; edit the originals at the root. Check: `npm run check:plugin-copies`.
- Both marketplace files pin their entry to the commit of the newest release tag, because an agent otherwise installs the plugin from `master`, whose version can have no release binary yet. `scripts/release.mts` owns their content: `release:cut` writes the new pin after the release's binaries exist, and `npm run release:pin-marketplaces` writes the pin for HEAD's newest tag. The check reads the newest tag before HEAD (`HEAD^`), because a tagged commit cannot pin its own SHA and keeps the previous release's pin until the pin commit that follows it. Check: `npm run release:verify` (it fails on any other pin).
- `scripts/codemap` and `scripts/codemap.ps1` resolve the binary in the same order and read the version from `Cargo.toml` first, then `plugin.json`, then `.claude-plugin/plugin.json` (the Claude Code folder's manifest). Change both together.
- Run `cargo publish --dry-run` with `--target-dir target/publish-verify`. In the shared `target` directory the dry-run takes the work tree's debug units, and cargo then calls them fresh after a source edit, so `cargo test` runs an old binary. Other sessions build in the same `target`, so remove only this package's units (`cargo clean -p ast-codemap`) and only when `cargo build -v` prints `Fresh ast-codemap` after a source edit.
- Pin every workflow action by commit SHA. A step that cannot do its job exits nonzero. Pass a workflow input to a shell step through `env:`.
- Keep CI and release workflows free of avoidable latency while preserving `ADR-0003` supply-chain hardening: keep `restore-cache: false` in `.github/workflows/release.yml`, smoke-test unpacked release archives directly without recompiling `tests/cli.rs` in `test` profile across all 6 build runners, gate Rust toolchains, AST tests, docs/Playwright checks, `check:diagnostics`, and `check:mcp-inspector` in `.github/workflows/ci.yml` on `needs.changes` path outputs, and keep `.github/workflows/docs.yml` path-filtered so non-docs and marketplace-pin commits skip redundant Pages deploys. Before explaining or tuning CI or release duration—or writing a rule about it—inspect exact per-step timestamps (`gh run view <run-id> --json jobs`), raw job logs (`gh api --allow-escape-sequences repos/<owner>/<repo>/actions/jobs/<job-id>/logs`), `git log`, and `docs/adr/0003-ci-workflows-and-tests.md`.
- Scripts are TypeScript modules (`.mts`) that `oxnode` runs. `npm run types` writes `docs/_generated/types` from the schemas that `scripts/generate-types.mts` lists; import those types instead of declaring a manifest type again.
