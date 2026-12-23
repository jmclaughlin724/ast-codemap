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

Update sources and [changelog](../../.github/RELEASING.md#changelog-and-version-consistency) together. For authorized regeneration use `CODEMAP_UPDATE_DOCS=1` with `cargo test --lib --locked -- docs_` and `cargo test -p xtask --locked -- docs_reference_is_current`. Verify without the flag.

For site changes run `npm run doctor`, `npm run validate` and `npm run check -- --isolated`. For schema or generated-type changes run `npm run test:contracts`. Build and audit only with authorization.
