---
trigger: glob
description: Shipped agent lifecycle hooks and project hook generation.
globs: "**/src/hooks.rs, **/src/hooks/**, **/claude/ast-codemap/hooks/**, **/codex/ast-codemap/hooks/**, **/antigravity/ast-codemap/**, **/hermes/ast-codemap/**, **/schemas/*hooks*, **/schemas/manifests/*hooks*, **/tests/cli/hooks.rs, **/tests/cli/hooks/**, **/docs/hooks.mdx, **/.claude/hooks/**"
---

# Hooks

## Shipped plugins

Use [host registrations](../../docs/hooks.mdx#shipped-plugin-hook-registrations), generated wire types and [shared policy](../../docs/adr/0002-agent-hooks.md#decisions). No `Stop` or `SubagentStop` checks against a shared checkout.

- Before direct or indirect writes, evaluate the [operation’s actual selection and reachable outcomes](../../docs/adr/0002-agent-hooks.md#selection-and-ordering). Reject indeterminate effects. Preserve valid config repair. No exemptions.
- After tools, sync disk changes and report failures. Keep concurrent findings separate and unreadable evidence intact.
- Test every affected adapter and run `cargo test -p xtask --locked -- hook_manifests_cover_mcp_tools_and_codex_limits`. Before claiming live enforcement, verify [dispatch and failure behavior](../../docs/hooks.mdx#what-can-block-a-write) through the configured host, not just the adapter.

## Project hooks

Keep one named action per `.claude/hooks/<Event>/<action>.mts`. `generate.mts` and `render.mts` own runners, cases, manifests and the [action table](../../.claude/hooks/ACTIONS.generated.md). Run `npm run check:hooks`.
