---
paths:
  - "src/hooks.rs"
  - "src/hooks/**"
  - "claude/ast-codemap/hooks/**"
  - "codex/ast-codemap/hooks/**"
  - "antigravity/ast-codemap/**"
  - "hermes/ast-codemap/**"
  - "schemas/*hooks*"
  - "docs/hooks.mdx"
  - ".claude/hooks/**"
---

# Hooks

## Shipped plugins

Use [host registrations](../../docs/hooks.mdx#shipped-plugin-hook-registrations), generated wire types and [shared policy](../../docs/adr/0002-agent-hooks.md#decisions). No `Stop` or `SubagentStop` checks against a shared checkout.

- Before direct or indirect writes, reject unknown targets and evaluate the complete ordered overlay. Preserve valid config repair. No exemptions.
- After tools, sync disk changes and report failures. Keep concurrent findings separate and unreadable evidence intact.
- Test every affected host and run `cargo test -p xtask --locked -- hook_manifests_cover_mcp_tools_and_codex_limits`.

## Project hooks

Keep one named action per `.claude/hooks/<Event>/<action>.mts`. `generate.mts` and `render.mts` own runners, cases, manifests and the [action table](../hooks/ACTIONS.generated.md). Run `npm run check:hooks`. Leave settings, activation and permissions under user control.
