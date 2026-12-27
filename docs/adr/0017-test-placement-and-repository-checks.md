# ADR-0017: Test placement and repository checks

## Status

Accepted, 2026-12-15 (implemented 2026-12-16). Supersedes the decisions of [ADR-0003](0003-ci-workflows-and-tests.md), [ADR-0014](0014-comment-budget.md) and [ADR-0016](0016-restricted-syntax.md) that place repository checks in `tests/cli.rs`.

## Code

`tests/cli/`, `xtask/`, `Cargo.toml`, `clippy.toml`, `package.json`, `.github/workflows/ci.yml`, `src/cli.rs`, `src/mcp.rs`, `src/repo.rs`, `src/lang/js.rs`, `src/hooks.rs`, `benches/support.rs`, `benches/hook_inputs.rs`

## Context

- On 2026-12-15 `tests/cli.rs` held 12,289 lines and 134 tests in one file with no modules. It mixed tests that run the `codemap` binary, 18 repository checks, and launcher and installer tests. No earlier decision chose one file.
- `npm run check:policy` compiled for 1 m 13 s to run 5 tests in 0.41 s, with 112 filtered out (CI run `49411154476`, job "Docs and release gate").
- Cargo builds each `tests/*.rs` file as its own binary and suggests one integration test split into modules (`doc/book/src/reference/cargo-targets.md`, "Integration tests"). A test of several files is `tests/<name>/main.rs`, and its binary takes the directory name (`doc/book/src/guide/project-layout.md`). Cargo's own suite is one binary, `tests/testsuite/main.rs`, with one module per command, and its shared harness is the `cargo-test-support` crate.
- rust-analyzer tests at three system boundaries and writes few tests at the outermost stdio boundary. Its tidy and code-generation checks are `#[test]` functions in the `xtask` workspace crate, run by `cargo test` (`docs/book/src/contributing/architecture.md`, "Testing"; `xtask/src/tidy.rs`). Documentation generated from the product's own types is a unit test in the owning module (`crates/rust-analyzer/src/config.rs`, `generate_config_documentation`). Cargo's `xtask-lint-docs` depends on the `cargo` library to read the definitions it checks.
- The Rust Reference encourages `foo.rs` plus `foo/` over `foo/mod.rs` (`items.mod.outlined.search-mod`). rust-analyzer follows it; cargo enforces the opposite style with `clippy::self_named_module_files`. Both enforce one style with a `clippy::module_style` lint.
- Neither cargo nor rust-analyzer enables `clippy::too_many_lines` or checks file length. Cargo's `[workspace.lints.clippy]` allows `all`; rust-analyzer allows `restriction` and does not enable `pedantic`.

## Decisions

- A test that runs the `codemap` binary is a module of one integration binary, `tests/cli/main.rs`: `index`, `query`, `lang` (`rust`, `go`, `python`, `js`), `mcp`, `lsp`, `hooks` (`claude`, `codex`, `antigravity`), and `launcher`. `main.rs` holds only `mod` declarations. The target keeps the name `cli`.
- Shared harness code lives in `tests/cli/support.rs` and `tests/cli/support/` (`hook_input`, `mcp`, `lsp`, `release`). Each hook event has one input builder, built on the generated types in `src/generated.rs`. Tests import each item from its declaring module; nothing is re-exported.
- A test of one module's logic through its Rust API is a `#[cfg(test)] mod tests` in that module. Documentation generated from product types is a unit test in its owner: the CLI reference in `src/cli.rs`, the config schema in `src/repo.rs`, and the MCP tool schemas in `src/mcp.rs` through `ToolRouter::list_all`. Each writes its files when `CODEMAP_UPDATE_DOCS=1` is set and fails on a stale file otherwise. The check that `jest_test_fn_names` matches the pinned upstream source is a unit test in `src/lang/js.rs`.
- Rust repository checks are `#[test]` functions in `xtask`, not additional integration binaries. `xtask/src/tidy.rs` checks hook registrations, plugin distributions, package manifests, repository hygiene and language-specific syntax. The unused-export check follows runtime imports throughout `components/` using the same resolver as the product. Type-only imports do not consume runtime exports. `xtask/src/codegen.rs` checks generated references against their sources. `xtask` depends on the `ast-codemap` library for the items it checks against. `cargo test --workspace` runs these checks.
- `npm run test:contracts` exercises package and workflow command resolution in `tests/repository.cases.mts`, release checks against synthetic records in `tests/release-identity.cases.mts`, and declaration generation in `schema-validation.cases.mts`. Built-site browser checks live in `tests/docs/`. The diagnostics and Inspector suites run against the same verified `CODEMAP_BIN`.
- A module with children is `foo.rs` plus `foo/`. The bench modules that both `[[bench]]` targets share become `benches/hook_inputs.rs` and `benches/support.rs`, and `[package]` sets `autobenches = false`, because Cargo would otherwise discover each file as a bench target (Cargo book, "Target auto-discovery"). `[workspace.lints.clippy]` denies `mod_module_files`, `pub_use`, `wildcard_imports`, `enum_glob_use` and `as_conversions`. `clippy.toml` sets `warn-on-all-wildcard-imports = true`. `wildcard_imports` and `enum_glob_use` return early for test crates (`is_test_crate()` in `clippy_lints/src/wildcard_imports.rs`), so `xtask` tidy rejects glob imports in `#[cfg(test)]` modules and `tests/` with `tree-sitter-rust` (`use_wildcard` nodes), the parser the repository checks already use. No line-count limit applies.
- Moving a test, check or command leaves no forwarding module, alias or old command name, and every caller is changed in the same commit (user, 2026-12-15: "NO RE-EXPORTS. NO SHIMS. NO CASTS. NO BACKWARDS COMPATIBILITY. DIRECT IMPORTS ONLY.").
