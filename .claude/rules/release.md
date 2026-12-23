---
paths:
  - ".github/**"
  - "package.json"
  - "server.json"
  - "plugin.json"
  - "mcp.json"
  - ".claude-plugin/**"
  - ".agents/**"
  - "claude/**"
  - "codex/**"
  - "antigravity/**"
  - "hermes/**"
---

# Plugins and release

- Keep each `<host>/ast-codemap/` self-contained. No escaping links or embedded docs site. Follow the [release contract](../../.github/RELEASING.md) and [local activation](../../.github/RELEASING.md#local-claude-code-development).
- Run `cargo test -p xtask --locked -- plugin_manifests_and_versions_are_consistent` and `cargo test --locked --test cli plugin_folder_launchers_run_a_release_binary_or_name_the_release`. Never clean shared targets.
- Verify the exact revision and [workflow conditions](../../docs/adr/0003-ci-workflows-and-tests.md). Update pins with `gh actions-lock`; verify with `gh actions-lock --verify`. Pin reusable workflows by full SHA.
- Separate recovery from changes to triggers or gates. Only a dispatched release with `publish` selected may publish.
