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

- Each agent installs its own plugin folder: Claude Code `claude/ast-codemap/` (from `.claude-plugin/marketplace.json`), Codex `codex/ast-codemap/` (from `.agents/plugins/marketplace.json`, which Codex reads before the Claude Code file), Antigravity `antigravity/ast-codemap/`, and Hermes `hermes/ast-codemap/` (`hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap`), because a Hermes subdirectory install scans only that folder. Claude Code and Codex copy the plugin folder into their cache, and Claude Code runs `npm install` in a plugin whose root holds `package.json` and a lockfile, so no plugin folder holds the docs site. Check: `cargo test -p xtask --locked -- plugin_manifests_and_versions_are_consistent`.
- The plugin folders hold copies of the launchers, the skill, `mcp.json` and the icons, because an agent rejects a path or symlink that leaves the plugin folder. `release:prepare` writes them from the list in `scripts/release.mts`; edit the originals at the root. Check: `npm run check:plugin-copies`.
- Both marketplace files use unpinned local plugin paths (`"./claude/ast-codemap"` in `.claude-plugin/marketplace.json`, `{ "source": "local", "path": "./codex/ast-codemap" }` in `.agents/plugins/marketplace.json`) so agents track the default branch automatically with no post-release pin commit. Check: `npm run check:repository` (fails on any `ref`/`sha` pin or drift).
- `scripts/codemap` resolves the binary in lockstep order and reads the version from `Cargo.toml` first, then `plugin.json`, then `.claude-plugin/plugin.json` (Claude Code), then `plugin.yaml` (Hermes).
- Run `cargo publish --dry-run` with `--target-dir target/publish-verify`. In the shared `target` directory the dry-run takes the work tree's debug units, and cargo then calls them fresh after a source edit, so `cargo test` runs an old binary. Other sessions build in the same `target`, so remove only this package's units (`cargo clean -p ast-codemap`) and only when `cargo build -v` prints `Fresh ast-codemap` after a source edit.
- Pin every action to its source repository and commit in `.github/workflows/actions.lock`. Run `gh actions-lock` after changing action references and `gh actions-lock --verify` to check them. Pin external reusable workflows by full commit SHA because the lockfile does not cover those calls. A step that cannot do its job exits nonzero. Pass a workflow input to a shell step through `env:`.
- A release merge can publish packages and tags. Verify the target branch, authorization, required checks and release credentials before publication. Keep publication separate from routine validation. Follow the [CI and release decisions](../../docs/adr/0003-ci-workflows-and-tests.md) for platform checks, isolated packaging and workflow concurrency. Confirm each published artifact before reporting release success. Refresh installed plugins only with explicit authority.
- Use job timestamps and logs at the exact commit to diagnose CI duration. Check the scripts and workflow conditions before attributing a delay to any step.
- Scripts are TypeScript modules (`.mts`) that `oxnode` runs. `npm run types` writes `docs/_generated/types` from the schemas that `scripts/generate-types.mts` lists; import those types instead of declaring a manifest type again.
