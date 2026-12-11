---
paths:
  - "docs/**"
  - "README.md"
  - "components/**"
  - "blume.config.ts"
  - "evals.yaml"
  - "skills/**"
---

# Docs

- A page claims only what the engine does. Before you write that a language, edge kind or directive is supported, find the code that produces it, because a resolver arm with no producer is not support. Check: `cargo test --test cli docs_`.
- Include generated text with `<include>./_generated/<file></include>` instead of copying it into a page. `docs/_generated/` is written by `CODEMAP_UPDATE_DOCS=1 cargo test --test cli docs_reference_is_current`, `npm run types` and the benchmark scripts; edit their owner, not the generated file.
