# ast-codemap

`ast-codemap` is a Rust binary, `codemap`, that indexes a git work tree into SQLite and serves the index to coding agents through a CLI, an MCP stdio server and lifecycle hooks. The TypeScript in this repository is the docs site, the release script and the benchmarks.

## Checks

- Rust: `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. One integration test: `cargo test --test cli <test_name>`.
- TypeScript and docs: `npm run lint`, `npm run typecheck`, `npm run format:check`.
- Plugin manifests: `npm run check:repository` (each manifest against its schema in `schemas/manifests/` and `schemas/claude-code/`, the plugin copies, the marketplace pins and both `claude plugin validate` commands, as CI runs it) and `agy plugin validate antigravity/ast-codemap --strict`, which only a local run has; `npm run release:verify` runs both.
- This repository's Claude Code hooks: `npm run check:hooks`.
- Restricted syntax: `npm run lint` (the `eslint-js/no-restricted-syntax` selectors in `.oxlintrc.json`, whose cases `npm run check:restricted-syntax` runs); [ADR-0016](docs/adr/0016-restricted-syntax.md) says what each refuses and why.
- Comments: `npm run lint` (the `comments/budget` rule of `lint/comments.mts`, whose cases `npm run check:comments` runs) and `cargo test --test cli rust_comments_stay_within_the_comment_budget`. Both hold each file to its entry in `lint/comment-budget.json`; `CODEMAP_UPDATE_COMMENT_BUDGET=1` lowers the Rust entries.
- Release: `npm run release:prepare -- <X.Y.Z>`, `npm run release:verify`, `npm run release:cut`. A release is cut only with `release:cut`, because a hand-pushed tag skips its checks.

## Before you touch a file

- The rules in `.claude/rules/` (`rust.md`, `hooks.md`, `release.md`, `docs.md`) load when you read a file in their area; read the file before you edit it.
- Make the same change in several files with one `npx ast-grep` rewrite (`ast-grep run -p <pattern> -r <rewrite> -l rust|ts`): preview it without `-U`, apply it once with `-U`, then run the checks. Use the Edit tool where each site needs its own decision.
- Write no comment. Put a reason the code cannot show in a decision record in `docs/adr/`, and a workaround in a GitHub issue, because the comment budget only falls; `/delete-comment` runs a cleanup. The Rust doc comments that remain are `clap` help text and `schemars` schema descriptions, and `cargo test --test cli docs_` fails when one changes.
- The Claude Code plugin declares its MCP server in `mcpServers` of `claude/ast-codemap/.claude-plugin/plugin.json`. Add no root `.mcp.json`, because Claude Code also reads that file as this repository's project configuration, where `${CLAUDE_PLUGIN_ROOT}` is unset and the server fails to start. Check: `claude mcp list` in this repository lists no failed `ast-codemap` server.
- A push is the only test of a workflow. Say so in the report when a workflow changed and nothing was pushed.
- Run one docs build (`npm run build`, or `npm run release:verify`, which runs it) at a time in this checkout, because a build empties `dist/` when it starts, so a second build makes the first fail with `ERR_MODULE_NOT_FOUND`. Wait for the other session's build to end before you start one.
