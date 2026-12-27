# ADR-0006: Docs site and generated images

## Status

Accepted, 2026-12-11.

## Code

`blume.config.ts`, `theme.css`, `components/`, `public/og/manifest.json`, `marketing/assets/manifest.json`

## Context

The docs site is a Blume build of `docs/`, deployed to GitHub Pages. Its components and the image generators show figures from the generated data files ([ADR-0005](0005-benchmarks-and-oracle.md)).

## Decisions

- The published site is a static build, because GitHub Pages serves files only. The in-page assistant and the docs MCP server need server output, so the site ships neither.
- `blume.config.ts` and `components.ts` export plain objects. Blume validates both when it loads them, and its `defineConfig` and `defineComponents` helpers only return their input.
- Page feedback is off, because no analytics adapter is configured, so a rating would be recorded nowhere.
- `docs/adr/` is in `content.exclude`, so the decision records stay out of the published site.
- The accent is `#B44708` on `#F2F1EC` (4.83:1) in light mode and `#F26A1B` on `#0E0E0D` (6.30:1) in dark mode. The chips on the dark terminal blocks keep a contrast of at least 7:1 (WCAG AAA) on `--terminal` in both themes.
- `theme.css` holds every token and component style in one file, because Blume inlines `theme.css` into `.blume/`. The inline-code rule has a specificity of at least (0, 1, 2), so it overrides Blume's built-in rule, also inside the not-prose MDX wrappers.
- A component renders each figure into `data-*` attributes at build time. Its browser script only copies the attributes of the selected tab into the panel, and a missing element or attribute throws.
- Group views and their browser modules by feature. `components/shared/plugin.ts` supplies metadata independently of benchmark reports. `components/shared/measurements.ts` reads the recorded measurements at build time. Keep validation on the build side; no browser module imports it. The site does not regenerate benchmark reports or images.
- A browser script starts once for each component root on every page that holds one (`onComponentPage`). Astro's client router keeps the module loaded across navigations and fires `astro:page-load` after each one, so a page without the component is a normal case.
- `change` writes the minus sign as U+2212, because no `Intl.NumberFormat` option writes it for `en-US`.
- Marketing images keep type of at least 22 px on 1080×1350 slides and 1080×1080 videos, 20 px on 1600×900 cards, 21 px on 1920×1080 videos and 26 px on 1080×1920 shorts, and `marketing/assets/codemap-linkedin-carousel.pdf` must reproduce the rendered slide PNGs deterministically. The asset generator and completeness verifier are unavailable.
- `npm run check:html` runs unmodified `html-validate` on `dist/**/*.html`. The separate Playwright and `@axe-core/playwright` checks in `tests/docs/accessibility.spec.ts` run in the CI docs job. They must cover both dark and light themes, `prefers-reduced-motion: reduce`, WAI-ARIA tablists (`Arrow`/`Home`/`End`, roving `tabindex`, `aria-controls` -> `role="tabpanel"`), copy-button state recovery, visible accessible diagrams in dark mode, and absence of collapsed inline Markdown syntax. `.oxlintrc.json` enables the built-in `jsx-a11y` plugin alongside Astro client script linting.
