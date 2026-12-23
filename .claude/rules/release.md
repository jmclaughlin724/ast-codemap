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

- Keep each `<host>/ast-codemap/` self-contained, including its macOS POSIX `scripts/codemap`. No escaping links or embedded docs site. Hermes installs its subdirectory. Use unpinned local marketplace paths and [checked-in manifest types](docs.md). Reject drift in launchers, skills, MCP settings, hooks and icons.
- Claude can [load a local folder in place](https://code.claude.com/docs/en/plugins/loading#in-place-and-copied-plugins). Check `readFromFolder` before `installPath`. Follow [local activation](../../.github/RELEASING.md#local-claude-code-development) before starting or reloading against changed inputs. Activation and refresh require explicit authority.
- Run `cargo test -p xtask --locked -- plugin_manifests_and_versions_are_consistent` and `cargo test --locked --test cli plugin_folder_launchers_run_a_release_binary_or_name_the_release`. For packaging, use the [isolated target and notice checks](../../.github/RELEASING.md#required-verification). Never clean shared targets to fix stale results.
- Verify the exact revision, logs, timestamps and [workflow conditions](../../docs/adr/0003-ci-workflows-and-tests.md) before repairing CI. Pass inputs through `env:`. Fail nonzero on errors. Update action pins with `gh actions-lock` and verify with `gh actions-lock --verify`. Pin reusable workflows by full SHA.
- Separate recovery from changes to triggers or gates. Resolve conflicting evidence first. A merge can publish. Confirm authority, target, checks and credentials before publication. Verify each published artifact independently.
