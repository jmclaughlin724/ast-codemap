# ADR-0016: Restricted syntax through oxlint-plugin-eslint

## Status

Accepted, 2026-12-11.

## Code

`.oxlintrc.json` (`eslint-js/no-restricted-syntax`, `typescript/no-restricted-types`), `lint/restricted-syntax.cases.mts`, `lint/comments.cases.mts`, `scripts/check-mcp-inspector.mts`

## Context

Some forms type-check but tell the compiler something it never checks. A type predicate or assertion signature is trusted, not checked: `(value: unknown): value is string => true` and an empty-bodied `asserts value is number` both pass TypeScript 6.0.3 and tsrs. Ajv's `compile<T>()` does not check `T` against a schema written beside it: `compile<{ count: number }>` over a schema that types `count` as a string type-checks, accepts `"seven"`, and `count * 2` is `NaN` (probe, 2026-12-11).

Each of these forms is decided by syntax alone, so a lint rule enforces it instead of review. Oxlint 1.97.0 has no native `no-restricted-syntax` (`oxlint --rules`), and Oxc declined to add one because its JS plugins run ESLint's rule ([oxc-project/oxc#26171](https://github.com/oxc-project/oxc/issues/26171)).

## Decisions

- `oxlint-plugin-eslint`, Oxc's package of ESLint's core rules for Oxlint, is registered as the JS plugin `eslint-js`. It is pinned to the installed `oxlint` version, because Oxc publishes both from one repository at one version, and `npm run check:restricted-syntax` fails when the versions differ.
- `eslint-js/no-restricted-syntax` refuses:
  - `TSTypePredicate`, which covers `x is T`, `asserts x is T` and `this is T`. An inferred predicate has no such node and passes.
  - A type argument on `compile` whose schema is an object literal, unless the object names a `$ref`, because a `$ref` points into a schema generated from the same type (`.claude/hooks/protocol/event.mts`). MCP results are validated with the MCP SDK's own schemas (`ListToolsResultSchema`, `ToolSchema`, `CallToolResultSchema`).
  - An `as const` argument at a call site; the callee takes a `const` type parameter instead.
  - `ReturnType` or `Parameters` over anything but a `typeof` query, and `Awaited` over anything but a `typeof` query or the `ReturnType` of one. `typescript/no-restricted-types` no longer bans these three names, because a type query of an export reads its owner and cannot drift from it; the other derived utility types stay banned.
- A mirrored enum, a mutated `as const` value and a mapped type that copies a named shape need the owner's schema, data flow or a type comparison, so they stay with review.
- `lint/restricted-syntax.cases.mts` runs the repository's own `npm run lint` on one file of refused forms and one of allowed forms, and asserts the exact lines the rule reports, so a selector that stops matching or starts over-matching fails the check.
- JS plugin rules run only in Node.js through npm `oxlint`; the Rust-only `oxlint` binary accepts a config that names `jsPlugins` and skips their rules without a report (`crates/oxc_linter/src/config/rules.rs` at Oxc `574b02e`). Every lint lane here runs npm `oxlint`.
