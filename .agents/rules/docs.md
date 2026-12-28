---
trigger: glob
description: Documentation sources, generated references, and Blume site checks.
globs: "**/docs/**, README.md, **/components/**, components.ts, **/tests/docs/**, **/schemas/**, schema-validation*.mts, blume.config.ts, evals.yaml, **/skills/**"
---

# Documentation

Update sources and [changelog](../../.github/RELEASING.md#changelog-and-version-consistency) together. To regenerate, use `CODEMAP_UPDATE_DOCS=1` with `cargo test --lib --locked -- docs_` and `cargo test -p xtask --locked -- docs_reference_is_current`. Verify without the flag.

For site changes run `npm run doctor`, `npm run validate` and `npm run check -- --isolated`. For schema or generated-type changes run `npm run test:contracts`.

For shared layout changes, verify the rendered hierarchy on pages with and without article sections. Use a fresh build for `npm run audit`, `npm run check:html` and `npx --no-install playwright test -c tests/docs/playwright.config.ts`. Keep the [release checks](../../.github/RELEASING.md#required-verification) separate from source validation.
