# ADR-0014: Comments are banned, and a budget holds the ones that remain

## Status

Accepted, 2026-12-11.

## Code

`lint/comments.mts`, `lint/comment-budget.json`, `lint/comments.cases.mts`, `tests/cli.rs` (`rust_comments_stay_within_the_comment_budget`), `.oxlintrc.json`

## Context

A comment drifts from the code it describes, and a comment that explains a workaround lets the workaround pass review. The code owns what it does, these records own why, and the GitHub issues own each workaround. Some comments cannot go at once: Rust doc comments under a `clap` derive are the CLI's `--help` text, and under a `schemars::JsonSchema` derive they are the descriptions of the MCP tool and config schemas.

## Decisions

- `lint/comment-budget.json` maps a file to the number of comments it may hold. A file without an entry may hold none. An entry only falls: a file above its entry fails, and an entry above its file's count fails too, until the entry is lowered or removed.
- Oxlint checks JavaScript and TypeScript with the `comments/budget` rule of the local JS plugin `lint/comments.mts`, because Oxlint has no native rule that refuses every comment: `eslint/no-inline-comments` covers only a comment on a line of code, and `eslint/no-warning-comments` only listed terms. The maintained `eslint-plugin-no-comments` (1.2.1) refuses comments but has no per-file count, so it cannot hold a budget. The rule offers the deletion as a suggestion, not a safe fix, so an edit hook that applies safe fixes never drops a decision silently. A shebang is not a comment.
- Oxlint does not lint Rust, so `cargo test --test cli rust_comments_stay_within_the_comment_budget` counts the `line_comment` and `block_comment` nodes of each tracked `.rs` file with `tree-sitter-rust`, the parser the crate already uses. `CODEMAP_UPDATE_COMMENT_BUDGET=1` lowers each Rust entry to its count and never raises one.
- The rule's override excludes `docs/_generated/**`. `json-schema-to-typescript` 16.0.0 writes a JSDoc block for every schema `description` and has no option to leave them out (`Options` in `dist/src/index.d.ts`; `generator.js` line 437), so its output cannot comply. Those comments change only through the schema descriptions they copy.
- The remaining Rust doc comments are runtime text. `cargo test --test cli docs_` fails when one changes, because the generated CLI reference and schemas in `docs/_generated/` must match the binary.
- YAML, shell, PowerShell, SQL, CSS, HTML and Astro files have no comment check. The workflows keep the `# vN` label after each pinned action SHA ([ADR-0003](0003-ci-workflows-and-tests.md)).
