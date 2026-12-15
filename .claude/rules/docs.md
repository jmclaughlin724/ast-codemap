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
- `docs/upstream-compatibility.mdx` ("Verified missing native upstream capabilities") and `docs/adr/*.md` are dated point-in-time records, never authoritative upstream proof. Before citing or preserving any listed workaround or upstream limitation, re-verify all 6 falsification axes in the current session—pinned source, first-party companion package exports, and actual dependency ownership across root and nested manifests (`npm ls`, `cargo tree -i`); owned producer/input root cause; global and scope-isolation/partitioning probes; all release channels beyond `latest` (`npm view <pkg> dist-tags --json`, `gh api .../releases` including prereleases, open/merged upstream PRs, and crates.io `max_version` alongside `max_stable_version`); native flags/schemas; and every owned caller/sub-package—and delete the workaround as soon as an upstream or scoped native path resolves it.
- Include generated text with `<include>./_generated/<file></include>` instead of copying it into a page. `docs/_generated/` is written by `CODEMAP_UPDATE_DOCS=1 cargo test --test cli docs_reference_is_current`, `npm run types`, and the benchmark scripts; run `npm run format` afterward so generated `docs/_generated/*.json` schemas match `oxfmt --check`, and edit their owner rather than the generated file.
