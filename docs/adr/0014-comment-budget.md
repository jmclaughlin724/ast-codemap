# ADR-0014: Comments are banned, and a budget holds the ones that remain

## Status

Accepted, 2026-12-11 (updated 2026-12-11 to replace custom JS plugin `lint/comments.mts` with in-process `oxc_parser`). The placement of these checks in `tests/cli.rs` is superseded by [ADR-0017](0017-test-placement-and-repository-checks.md) (2026-12-15).

## Code

`lint/comment-budget.json`, `xtask/src/tidy.rs` (`rust_comments_stay_within_the_comment_budget`, `js_ts_comments_and_restricted_syntax`), `.oxlintrc.json`

## Context

A comment drifts from the code it describes, and a comment that explains a workaround lets the workaround pass review. The code owns what it does, these records own why, and the GitHub issues own each workaround. Some comments cannot go at once: Rust doc comments under a `clap` derive are the CLI's `--help` text, under a `schemars::JsonSchema` derive they are the descriptions of the MCP tool and config schemas, and `examples/` keeps minimal doc comments.

## Decisions

- `lint/comment-budget.json` maps tracked Rust files to the number of comments each may hold. A file without an entry may hold none. An entry only falls: a file above its entry fails, and an entry above its file's count fails too, until the entry is lowered or removed.
- `.oxlintrc.json` enforces zero comments natively across all non-generated JS/TS/Astro files via `eslint/no-warning-comments` (`terms: [""], location: "anywhere"`, which allows leading shebangs and rejects empty `//` and `/**/` comments). Because pure-Rust `oxlint` still honors inline `// oxlint-disable-line` comments (`respectOxlintDisableDirectives` does not exist), `cargo test -p xtask --locked -- js_ts_comments_and_restricted_syntax` also parses every tracked non-generated JS/TS/Astro file in-process with `oxc_parser` (`oxc`) and fails if any comment token exists (a leading shebang is not a comment). `.oxlintrc.json` carries zero `jsPlugins`.
- Oxlint does not lint Rust, so `cargo test -p xtask --locked -- rust_comments_stay_within_the_comment_budget` counts the `line_comment` and `block_comment` nodes of each tracked `.rs` file with `tree-sitter-rust`, the parser the crate already uses. `CODEMAP_UPDATE_COMMENT_BUDGET=1` lowers each Rust entry to its count and never raises one.
- `docs/_generated/**` is excluded from the JS/TS comment check. `json-schema-to-typescript` 16.0.0 writes a JSDoc block for every schema `description` and has no option to leave them out (`Options` in `dist/src/index.d.ts`; `generator.js` line 437), so its output cannot comply. Those comments change only through the schema descriptions they copy.
- The remaining Rust doc comments on CLI/MCP/config items are runtime text. `cargo test --lib --locked -- docs_` and `cargo test -p xtask --locked -- docs_` fail when one changes, because the generated CLI reference and schemas in `docs/_generated/` must match the binary.
- YAML, shell, PowerShell, SQL, CSS, HTML and Astro files have no comment check. The workflows keep the `# vN` label after each pinned action SHA and explanatory comments on `permissions:` blocks ([ADR-0003](0003-ci-workflows-and-tests.md)).
