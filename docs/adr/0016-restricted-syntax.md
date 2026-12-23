# ADR-0016: Restricted syntax through in-process oxc_parser AST checks

## Status

Accepted, 2026-12-11 (updated 2026-12-11 to move restricted-syntax enforcement from `jsPlugins` into `tests/cli.rs` via `oxc_parser`). The placement of these checks in `tests/cli.rs` is superseded by [ADR-0017](0017-test-placement-and-repository-checks.md) (2026-12-15).

## Code

`xtask/src/tidy.rs` (`js_ts_comments_and_restricted_syntax`), `.oxlintrc.json` (`typescript/no-restricted-types`)

## Context

Some forms type-check but tell the compiler something it never checks. A type predicate or assertion signature is trusted, not checked: `(value: unknown): value is string => true` and an empty-bodied `asserts value is number` both pass `tsrs` (TypeScript 7.1). Ajv's `compile<T>()` does not check `T` against a schema written beside it: `compile<{ count: number }>` over a schema that types `count` as a string type-checks, accepts `"seven"`, and `count * 2` is `NaN` (probe, 2026-12-11).

Oxlint 1.97.0 has no native `no-restricted-syntax` (`oxlint --rules`), no blanket `export { x } from` ban (`oxc/no-barrel-file` flags `export *` only), and no regex-literal ban, and Oxc declined to add `no-restricted-syntax` natively ([oxc-project/oxc#26171](https://github.com/oxc-project/oxc/issues/26171)). Worse, pure-Rust `oxlint` silently ignores `jsPlugins` (`crates/oxc_linter/src/config/rules.rs`).

## Decisions

- `.oxlintrc.json` declares zero `jsPlugins` and runs unmodified pure-Rust `oxlint` rules natively for `typescript/no-restricted-types`, `jsx-a11y`, `oxc/no-barrel-file` (`export * from`), `eslint/no-restricted-globals` (`RegExp`), `eslint/no-restricted-properties` (`globalThis.RegExp`, string regex methods, and `Math.random` in `**/*.astro`), `eslint/no-restricted-imports` (`ajv` / `ajv/*` value imports outside `schema-validation.mts` via `excludeFiles`), and `eslint/no-warning-comments` (zero comments on non-generated JS/TS/Astro files via `excludeFiles`).
- `cargo test -p xtask --locked -- js_ts_comments_and_restricted_syntax` (`npm run check:restricted-syntax`) verifies that `.oxlintrc.json` keeps all required native rules active (zero disabled `"off"` rules and zero `jsPlugins`) and complements `oxlint` by parsing every tracked non-generated JS/TS/Astro file in-process with `oxc_parser` (`oxc`, already pinned in `Cargo.toml`) for only the constructs `oxlint 1.97.0` still lacks natively (`export { ... } from` named re-exports, regex literals `/pattern/`, `TSTypePredicate`, inline `compile<T>({...})` schemas without `$ref`, inline `as const` in call arguments, `ReturnType`/`Parameters`/`Awaited` over non-`typeof` queries, and self-disabling `// oxlint-disable-line` comments).
- Untyped JSON map reads (`.get("`) in `src/`, Rust `#[allow(...)]`/`#![allow(...)]` attributes, silent `let _ = std::fs::` discards in `src/`, unsafe plugin launcher patterns (`HOME:-/tmp`, `cmd.exe`, `wget --header="Authorization`), and docs accuracy invariants (`blume.config.ts`, `components/PayloadTable.astro`) are checked in `xtask/src/tidy.rs` as well. Its separate installer-safety requirement remains blocked without the standalone installer.
- A mirrored enum, a mutated `as const` value, and a mapped type that copies a named shape remain covered by `typescript/no-restricted-types` and code review.
