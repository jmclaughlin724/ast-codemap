# ast-codemap

`ast-codemap` is a Rust binary, `codemap`, that indexes a git work tree into SQLite and serves the index to coding agents through a CLI, an MCP stdio server and lifecycle hooks. The TypeScript in this repository is the docs site, the release script and the benchmarks.

## Checks

- Rust: `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. One integration test: `cargo test --test cli <test_name>`.
- TypeScript and docs: `npm run lint`, `npm run typecheck`, `npm run format:check`.
- Plugin manifests: `npm run check:repository` (each manifest against its schema in `schemas/manifests/` and `schemas/claude-code/`, the plugin copies, the marketplace pins and both `claude plugin validate` commands, as CI runs it) and `agy plugin validate antigravity/ast-codemap --strict`, which only a local run has; `npm run release:verify` runs both.
- Release: `npm run release:prepare -- <X.Y.Z>`, `npm run release:verify`, `npm run release:cut`. A release is cut only with `release:cut`, because a hand-pushed tag skips its checks.

## What the code does not show

- Make the same change in several files with one `npx ast-grep` rewrite (`ast-grep run -p <pattern> -r <rewrite> -l rust|ts`): preview it without `-U`, apply it once with `-U`, then run the checks. Use the Edit tool where each site needs its own decision.
- `docs/_generated/` is written by `CODEMAP_UPDATE_DOCS=1 cargo test --test cli docs_reference_is_current`. Edit the Rust owner, not the generated file.
- Each agent installs its own plugin folder: Claude Code `claude/ast-codemap/` (from `.claude-plugin/marketplace.json`), Codex `codex/ast-codemap/` (from `.agents/plugins/marketplace.json`, which Codex reads before the Claude Code file), Antigravity `antigravity/ast-codemap/`, and Hermes `hermes/ast-codemap/` (`hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap`), because a Hermes subdirectory install scans only that folder. Claude Code and Codex copy the plugin folder into their cache, and Claude Code runs `npm install` in a plugin whose root holds `package.json` and a lockfile, so no plugin folder holds the docs site. Check: `cargo test --test cli plugin_manifests_and_versions_are_consistent`.
- The plugin folders hold copies of the launchers, the skill, `mcp.json` and the icons, because an agent rejects a path or symlink that leaves the plugin folder. `release:prepare` writes them from the list in `scripts/release.mts`; edit the originals at the root. Check: `npm run check:plugin-copies`.
- Both marketplace files pin their entry to the commit of the newest release tag, because an agent otherwise installs the plugin from `master`, whose version can have no release binary yet. `scripts/release.mts` owns their content: `release:cut` writes the new pin after the release's binaries exist, and `npm run release:pin-marketplaces` writes the pin for HEAD's newest tag. Check: `npm run release:verify` (it fails on any other pin).
- The Claude Code plugin declares its MCP server in `mcpServers` of `claude/ast-codemap/.claude-plugin/plugin.json`. Add no root `.mcp.json`, because Claude Code also reads that file as this repository's project configuration, where `${CLAUDE_PLUGIN_ROOT}` is unset and the server fails to start. Check: `claude mcp list` in this repository lists no failed `ast-codemap` server.
- The index file name holds `SCHEMA_VERSION` (`src/store.rs`). Raise it when a table or column changes, because an older index is not migrated. An extractor change needs no raise: each `files` row records the size and modification time of the binary that extracted it (`files.extractor`), and a sync by any other binary extracts that row again. Check: `cargo test --test cli another_codemap_binary_extracts_every_file_again`.

## Rust source

- `src/lang/**`, `src/resolve/**`, `src/store.rs` and `src/graph.rs` import nothing from `src/cli.rs`, `src/mcp.rs`, `src/hooks.rs` or `src/main.rs`, because the core serves every interface. Check: `./scripts/codemap diagnostics --json` reports no boundary violation.
- Several processes write one index at once (two `SessionStart` hooks, a `FileChanged` hook, the MCP server and the CLI). A write that adds to stored values re-reads, inside `Store::write`, the value it started from, because a read made before the transaction can be stale. Check: `cargo test --test cli concurrent_history_updates_count_each_commit_once`.
- A test returns `Result` and fails with `bail!`. `Cargo.toml` denies `as` conversions, `#[allow]`, `unwrap`, `expect` and the panicking macros, and forbids `unsafe`, in every target. The bench's `main` returns a `Result` instead of using `criterion_main!`, and `build.rs` reports a failure with `cargo::error`.
- Hook input and output types come from `schemas/*.schema.json` through `build.rs`. Refresh a schema with `npm run generate` in `schemas/`; write no hook type by hand. Antigravity publishes no hook schema, so `schemas/antigravity-hooks.ts` declares its wire format from the field tables of `antigravity.google/docs/hooks.md`, and `generate:antigravity` turns it into a schema.

## Hooks

- `codemap hook --agent <claude|codex|antigravity> <action>` reads each agent's own wire format. The manifests are `claude/ast-codemap/hooks/hooks.json` (Claude Code), `codex/ast-codemap/hooks/hooks.json` (Codex) and `antigravity/ast-codemap/hooks.json` (Antigravity).
- Name the tools in every edit-hook matcher, because each agent runs a group without a matcher on every tool call. The pre-edit hook runs for the tools whose input names the file: Claude Code `Edit|Write|NotebookEdit`, and Codex `^apply_patch$` (Codex reports every file edit as `apply_patch`). The post-edit hook also runs for every tool that can write a file without naming it, and re-syncs the whole index after it: Claude Code `Bash|PowerShell|Monitor` and every MCP tool but codemap's own; Codex `^Bash$` and `^mcp__.*$`; Antigravity `run_command`, `call_mcp_tool` and `^mcp_.*$`. Give a new agent or tool that can write files a post-edit matcher. Claude Code reads a matcher of plain names as a list of exact names; Codex and Antigravity read a regular expression, so anchor a pattern, and give each Antigravity tool its own group with its literal name, with a pattern only for eager MCP tools. In Codex and Antigravity, let the post-edit hook re-sync after codemap's own MCP calls too, because neither agent gives those tools a fixed name to exclude ([`docs/hooks.mdx`](docs/hooks.mdx)). Check: `cargo test --test cli hook_manifests_cover_mcp_tools_and_codex_limits`.
- `antigravity/ast-codemap/mcp_config.json` is `mcp.json` without each server's `type`, which `agy plugin validate --strict` refuses; `release:prepare` writes it, and `npm run check:plugin-copies` checks it.
- Antigravity ignores a hook that exits nonzero, so the Antigravity handler always exits `0` with JSON and reports its own failure: in the `SessionStart` `injectSteps` system message, and on stderr for `PostToolUse`, whose only documented output is `{}`.
- Antigravity runs a plugin hook with the plugin root as its working directory, so its commands use `./scripts/codemap`. Codex and Claude Code use `$PLUGIN_ROOT` and `${CLAUDE_PLUGIN_ROOT}`.
- No manifest names a `scripts/codemap.cmd`: Codex runs `codemap.ps1` through `commandWindows`, and every other manifest runs `scripts/codemap`. Add a `.cmd` launcher only together with a manifest that runs it.

## Release and workflows

- Run `cargo publish --dry-run` with `--target-dir target/publish-verify`. In the shared `target` directory the dry-run takes the work tree's debug units, and cargo then calls them fresh after a source edit, so `cargo test` runs an old binary. Other sessions build in the same `target`, so remove only this package's units (`cargo clean -p ast-codemap`) and only when `cargo build -v` prints `Fresh ast-codemap` after a source edit.
- Pin every workflow action by commit SHA. A step that cannot do its job exits nonzero. Pass a workflow input to a shell step through `env:`.
- Scripts are TypeScript modules (`.mts`) that `oxnode` runs. `npm run types` writes `docs/_generated/types` from the schemas that `scripts/generate-types.mts` lists; import those types instead of declaring a manifest type again.
- `scripts/codemap` and `scripts/codemap.ps1` resolve the binary in the same order and read the version from `Cargo.toml` first, then `plugin.json`, then `.claude-plugin/plugin.json` (the Claude Code folder's manifest). Change both together.
- A push is the only test of a workflow. Say so in the report when a workflow changed and nothing was pushed.

## Docs

- A page claims only what the engine does. Before you write that a language, edge kind or directive is supported, find the code that produces it, because a resolver arm with no producer is not support. Check: `cargo test --test cli docs_`.
- Include generated text with `<include>./_generated/<file></include>` instead of copying it into a page.
- Run one docs build (`npm run build`, or `npm run release:verify`, which runs it) at a time in this checkout, because a build empties `dist/` when it starts, so a second build makes the first fail with `ERR_MODULE_NOT_FOUND`. Wait for the other session's build to end before you start one.
