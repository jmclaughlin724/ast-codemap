# ADR-0016: Restricted syntax through in-process oxc_parser AST checks

## Status

Accepted, 2026-12-11 (updated 2026-12-11 to move restricted-syntax enforcement from `jsPlugins` into `tests/cli.rs` via `oxc_parser`).

## Code

`tests/cli.rs` (`js_ts_comments_and_restricted_syntax`), `.oxlintrc.json` (`typescript/no-restricted-types`), `scripts/check-mcp-inspector.mts`

## Context

Some forms type-check but tell the compiler something it never checks. A type predicate or assertion signature is trusted, not checked: `(value: unknown): value is string => true` and an empty-bodied `asserts value is number` both pass TypeScript 6.0.3 and `tsrs`. Ajv's `compile<T>()` does not check `T` against a schema written beside it: `compile<{ count: number }>` over a schema that types `count` as a string type-checks, accepts `"seven"`, and `count * 2` is `NaN` (probe, 2026-12-11).

Oxlint 1.97.0 has no native `no-restricted-syntax` (`oxlint --rules`), no blanket `export { x } from` ban (`oxc/no-barrel-file` flags `export *` only), and no regex-literal ban, and Oxc declined to add `no-restricted-syntax` natively ([oxc-project/oxc#26171](https://github.com/oxc-project/oxc/issues/26171)). Worse, pure-Rust `oxlint` silently ignores `jsPlugins` (`crates/oxc_linter/src/config/rules.rs`).

## Decisions

- `.oxlintrc.json` declares zero `jsPlugins` and runs unmodified pure-Rust `oxlint` rules (including `typescript/no-restricted-types` and `jsx-a11y`).
- `cargo test --test cli js_ts_comments_and_restricted_syntax` (`npm run check:restricted-syntax`) parses every tracked non-generated JS/TS file in-process with `oxc_parser` (`oxc`, already pinned in `Cargo.toml`) and verifies positive and negative fixture cases on every run. It refuses:
  - Comments in tracked non-generated JS/TS files (shebangs allowed).
  - `TSTypePredicate`, covering `x is T`, `asserts x is T`, and `this is T` (inferred predicates pass).
  - `new Ajv(` outside `scripts/validators.mts`.
  - A type argument on `compile` whose schema is an object literal, unless the object names a `$ref` pointing to a generated schema.
  - An `as const` argument at a call site; the callee takes a `const` type parameter instead.
  - `export { ... } from` and `export * from` re-exports.
  - Regex literals (`/pattern/`) and `new RegExp(...)`.
  - `ReturnType` or `Parameters` over anything other than a `typeof` query, and `Awaited` over anything other than a `typeof` query or the `ReturnType` of one.
  - `Math.random()` inside `components/*.astro` SSR frontmatter.
- Untyped JSON map reads (`.get("`) in `src/` are banned by `tests/cli.rs` as well.
- A mirrored enum, a mutated `as const` value, and a mapped type that copies a named shape remain covered by `typescript/no-restricted-types` and code review.
