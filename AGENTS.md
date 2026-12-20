# ast-codemap

Keep repository analysis independent of each agent’s wire format. Changes to shared hook policy require coverage through each affected host.

## Checks

Use npm in this checkout and in `schemas/`. Each owns a `package-lock.json`. Use pnpm only in workspaces that declare it, including the Grafana benchmark checkout and the separate `~/.claude` verification project. Run the host checks with `pnpm --dir ~/.claude verify project` and `pnpm --dir ~/.claude verify runtime`.

The oracle, self-diagnostic and MCP Inspector checks use `target/release-verify/release/codemap` by default. The release verifier builds it from this checkout and checks its SHA-256 before and after the plugin and CLI tests. For a separate test build, point `CODEMAP_BIN` at its absolute path. The installed CLI can report the same version while implementing an older protocol.

- Rust: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. One CLI integration test: `cargo test --test cli <test_name>`. Repository/policy checks: `cargo test -p xtask --locked`.
- TypeScript and docs: `npm run lint`, `npm run typecheck`, `npm run format:check`, `npm run check:oxcgen`.
- Python: `npm run check:ruff` (Ruff with `ruff.toml`, and `--ignore-noqa`) and `npm run check:pyright` (Pyright with `pyrightconfig.json`, after `npm run setup:pyright` builds `target/python/venv` from `scripts/oracle-requirements.txt` and fetches the pinned Hermes Agent source into `target/python/hermes-agent`, because upstream refuses a wheel build).
- Codex uses the installed `oxcgen@oxcgen` plugin for verification. Confirm its hooks are enabled and trusted before relying on them. A duplicate project hook can run the checker twice. Use the locked Oxcgen 0.7.5 on Apple Silicon for local checks and CI. The CLI supports both Apple Silicon and Intel Macs.
- Plugin manifests: `npm run check:repository` (each manifest against its schema in `schemas/manifests/` and `schemas/claude-code/`, the plugin copies, the unpinned local marketplace entries, and both `claude plugin validate` commands, as CI runs it) and `agy plugin validate antigravity/ast-codemap --strict`, which only a local run has; `npm run release:verify` runs both.
- This repository's hooks (Claude Code, Antigravity, and git pre-commit/pre-push): `npm run check:hooks` (and `npm run hooks:install` to enable `.githooks/pre-commit` — which also enforces Blume docs and changelog freshness via `check:staged-docs`, `check:types-generated`, `docs_*`, and `blume doctor`/`validate`/`check` — and `.githooks/pre-push`).
- Restricted syntax: `.oxlintrc.json` owns every rule supported natively by pure-Rust `oxlint`; `npm run check:restricted-syntax` (`cargo test -p xtask --locked -- js_ts_comments_and_restricted_syntax` using `oxc_parser`) enforces only the remaining syntax and directive rules proven absent from the pinned `oxlint` version ([ADR-0016](docs/adr/0016-restricted-syntax.md) records the rationale, and must be re-verified against `oxlint --rules --format=json` whenever `oxlint` is upgraded).
- Comments: `npm run check:comments` (`cargo test -p xtask --locked -- rust_comments_stay_within_the_comment_budget js_ts_comments_and_restricted_syntax`). Rust files are held to `lint/comment-budget.json` (`CODEMAP_UPDATE_COMMENT_BUDGET=1` lowers Rust entries), and non-generated JS/TS files allow zero comments.
- For an explicitly authorized release, follow [release policy](.claude/rules/release.md). Do not hand-push a tag. A review, audit or verification request does not authorize releasing or changing installed plugins.

## Before you touch a file

- Read the matching rule in `.claude/rules/` (`rust.md`, `hooks.md`, `release.md`, `docs.md`) before editing files in its area: Claude Code auto-loads `.claude/rules/` on Read, whereas Antigravity and Codex do not discover `.claude/rules/` automatically and must open the rule explicitly.
- Make the same change in several files with one `npx ast-grep` rewrite (`ast-grep run -p <pattern> -r <rewrite> -l rust|ts`): preview it without `-U`, apply it once with `-U`, then run the checks. Use the Edit tool where each site needs its own decision.
- Write no comment. Put a reason the code cannot show in a decision record in `docs/adr/`, and a workaround in a GitHub issue, because the comment budget only falls. The Rust doc comments that remain are `clap` help text, `schemars` schema descriptions, and `examples/` doc comments, and `cargo test --lib --locked -- docs_` plus `cargo test -p xtask --locked -- docs_` fail when a CLI or MCP schema doc comment changes.
- The Claude Code plugin declares its MCP server in `mcpServers` of `claude/ast-codemap/.claude-plugin/plugin.json`. Add no root `.mcp.json`, because Claude Code also reads that file as this repository's project configuration, where `${CLAUDE_PLUGIN_ROOT}` is unset and the server fails to start. Check: `claude mcp list` in this repository lists no failed `ast-codemap` server.
- A push is the only test of a workflow. Say so in the report when a workflow changed and nothing was pushed.
- Run one docs build (`npm run build`, or `npm run release:verify`, which runs it) at a time in this checkout, because a build empties `dist/` when it starts, so a second build makes the first fail with `ERR_MODULE_NOT_FOUND`. Wait for the other session's build to end before you start one.

<!-- oxcgen:start -->

## oxcgen Verification Policy

The authoritative JavaScript/TypeScript policy is configured in `.oxlintrc.json` (with optional overrides in `oxcgen.toml`).
Verify edits with `oxcgen verify` or the `oxcgen_*` MCP tools before publishing. Do not silence findings with disable comments or unsafe casts.
<!-- oxcgen:end -->
