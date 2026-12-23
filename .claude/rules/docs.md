---
paths:
  - "docs/**"
  - "README.md"
  - "components/**"
  - "blume.config.ts"
  - "evals.yaml"
  - "skills/**"
---

# Documentation

- Trace each support claim to its producer. A resolver alone proves nothing. Update the site and [changelog](../../.github/RELEASING.md#changelog-and-version-consistency) together.
- Treat ADRs and [compatibility notes](../../docs/upstream-compatibility.mdx) as dated evidence. Before retaining a workaround, check pinned sources and companion exports, root and nested dependencies, the failing producer, isolated and combined behavior, native flags and schemas, every caller, and release channels including prereleases and upstream fixes. Remove resolved workarounds. Identify missing evidence; do not assert an unverified limitation.
- Include generated text via `<include>./_generated/<file></include>`. For authorized Rust regeneration, set `CODEMAP_UPDATE_DOCS=1` on `cargo test --lib --locked -- docs_` and `cargo test -p xtask --locked -- docs_reference_is_current`. Format changed outputs. Verify both suites with `docs_` and no update flag.
- Run `npm run check:types-generated`, `npm run doctor`, `npm run validate` and `npm run check -- --isolated`. Build and audit only with authorization. These checks do not establish staged parity, benchmark freshness or browser accessibility.
