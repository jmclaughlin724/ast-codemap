---
trigger: glob
description: Self-contained plugins, manifest consistency, and release verification.
globs: "**/.github/RELEASING.md, **/.github/workflows/release.yml, **/.github/workflows/install-pins.yml, **/.github/workflows/installers.yml, **/.github/workflows/docs.yml, **/.githooks/**, **/Formula/**, **/tests/release-identity.cases.mts, **/docs/changelog/**, server.json, plugin.json, mcp.json, **/.claude-plugin/**, **/.agents/plugins/**, **/claude/**, **/codex/**, **/antigravity/**, **/hermes/**"
---

# Plugins and release

- Keep each `<host>/ast-codemap/` self-contained. No escaping links or embedded docs site. Follow the [release contract](../../.github/RELEASING.md) and [local development](../../.github/RELEASING.md#local-claude-code-development); use `/release` ([release skill](../skills/release/SKILL.md)) when explicitly cutting or recovering a release.
- Run `cargo test -p xtask --locked -- plugin_manifests_and_versions_are_consistent` and `cargo test --locked --test cli plugin_folder_launchers_run_a_release_binary_or_name_the_release`. Never clean shared targets.
- Verify the exact revision and [workflow conditions](../../docs/adr/0003-ci-workflows-and-tests.md). Update pins with `gh actions-lock`; verify with `gh actions-lock --verify`. Pin reusable workflows by full SHA.
- Before choosing a release number, compare the public Rust API with the published crate and test CLI and MCP consumers separately. Follow [Cargo compatibility](https://doc.rust-lang.org/cargo/reference/semver.html): breaking a supported `0.x` API requires a new incompatible series. Draft notes do not authorize a version bump or publication.
- Verify the clean committed package, not just staged sources. Check the candidate binary separately from the normal installed launcher and resident host. A matching version alone does not prove equal behavior.
- Separate recovery from changes to triggers or gates. Pushing a `v*` tag publishes.
