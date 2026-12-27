# ADR-0010: Import graph, cycles and ranking

## Status

Accepted, 2026-12-11.

## Code

`src/graph.rs`, `src/store.rs`, `src/repo.rs`

## Context

The import graph serves cycles, impact and the ranked repository map. Each definition below decides which edges count.

## Decisions

- A cycle uses load-time edges only. Type-only imports, `import()` and Rust module edges do not form load-order cycles (`ImportKind::is_load_time`).
- Impact follows propagating edges only, so a Rust `mod` containment edge does not carry an edit to the parent module.
- For `export { A as B } from './first'`, match `A` against the upstream barrel and `B` against downstream imports. The index already records these names separately in `indirections.name` and `imports.symbols`.
- Impact crosses a pure re-export barrel only to a consumer whose imported symbols meet what the barrel re-exports from the reached file. A barrel re-exports a different symbol set from each file, so it is expanded once for every reached file that it re-exports from. The `HIR/index.ts` barrel of `facebook/react` is the case: it re-exports from two dependents of the seed, and its consumer uses only what the second one re-exports.
- Ranking follows networkx `pagerank`: weighted edges, dangling mass spread by the personalization vector, and convergence when the L1 change is below the node count times `tol`. `codemap init` writes the networkx defaults (`alpha=0.85`, `max_iter=100`, `tol=1e-06`).
