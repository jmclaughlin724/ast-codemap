# ADR-0009: Extraction and import resolution

## Status

Accepted, 2026-12-11.

## Code

`src/lang/js.rs`, `src/lang/tags.rs`, `src/resolve/`, `src/project.rs`

## Context

codemap extracts symbols and imports with upstream parsers (oxc for JS and TS, tree-sitter for Rust, Python and Go) and resolves imports to files. Each rule below follows the language's own reference.

## Decisions

### JavaScript and TypeScript

- Check retained callers against proposed providers and workspace manifests with the same resolver used for disk relinking. An unchanged caller can close a cycle when a newly added file outranks its previous target or a package becomes local.

- There is one resolver per module system, because `import` and `require` match different `exports` conditions (oxc-resolver `README.md`, "ESM" and "CJS"). Both share one cache. The conditions are `types`, `node`, and `import` or `require`; the resolver always matches `default`.
- A file extension that oxc does not accept (oxc accepts lower-case extensions only) makes one unparsed file, not a failed sync.
- oxc sets `is_flow_language` when a JavaScript file whose first comment holds `@flow` has any error (`oxc_parser` 0.162.0, `ParserReturn::is_flow_language`). Such a file is unparsed with the reason `flow`.
- A workspace package is reached through its self-reference, which applies `exports`. The direct subpaths apply only to a package without `exports`: "When the "exports" field is defined, all subpaths of the package are encapsulated and no longer available to importers" (nodejs.org/api/packages.html). `build_js_workspaces_from_db` discovers workspace `package.json` members (`js::WorkspacePkg { dir, has_exports }`) from all tracked `package.json` files once without re-reading `package.json` during relink, even when a workspace contains no indexed JS/TS files yet, and `sync()` rewalks and relinks after any manifest or config edit (`tsconfig*.json`, `jsconfig.json`, `package.json`, `pnpm-workspace.yaml`, `Cargo.toml`, `go.mod`, `go.work`, `pyproject.toml`, `.gitattributes`, `.codemap.toml`, `.codemap/config.toml`, `CODEOWNERS`).

### Rust

- An attribute marks test code when it is a `test` attribute, or `#[cfg(P)]` where `P` holds only when `test` is set: `all()` holds when every part holds, `any()` when one part does (the Rust Reference, "Conditional compilation").
- When the `TAGS_QUERY` of `tree-sitter-rust` captures a method as both `@definition.method` and `@definition.function` on one name span, the method is kept; `SymbolKind::Method` is emitted only when the enclosing `declaration_list` belongs to an `impl_item` or `trait_item`, so free functions inside inline `mod foo { fn bar() {} }` stay `SymbolKind::Function`. `#[macro_export]` marks a `macro_definition` as `exported: true`.
- `#[path = "..."]` names the file of the `mod` item on the same line, relative to the source file's directory (the Rust Reference, "The `path` attribute"). Both `rust_path_attr` and `rust_in_test_mod` skip intervening `line_comment` / `block_comment` sibling nodes when walking attributes.
- `include_str!`, `include_bytes!` and `include!` read a path relative to the current file. sqlx's file-query macros read a path relative to `CARGO_MANIFEST_DIR` (sqlx 0.9.1, docs.rs "Macros"). Each macro counts when it is named bare or through its own crate only.
- `cargo metadata --no-deps` runs once per workspace, so a broken manifest in one workspace does not fail the others. Recompute metadata when the set of indexed Rust sources changes: Cargo discovers targets even without manifest edits. Retry unavailable metadata on the next sync.
- Stop Rust module traversal when a source repeats in the active branch. Report incomplete coverage rather than evaluating conditional compilation or expanding recursive paths indefinitely. Sibling modules may still share a source.

### Go

- A test file is a file named `*_test.go` ("'Go test' recompiles each package along with any files with names matching the file pattern "\*\_test.go"", `go help test`); a `Test` function in another file is package code.
- `//go:embed` follows the `embed` package (Go 1.26, `src/embed/embed.go`, "Directives"): a `path.Match` pattern relative to the source file's directory, queried via `BTreeSet::range` over the literal non-wildcard prefix rather than scanning all tracked files. A pattern may not contain `.`, `..` or empty elements, or begin or end with a slash. A file that the pattern names is embedded whatever its name. A directory that it names embeds every file below it except names that begin with `.` or `_`, unless the pattern has the `all:` prefix. Relative Go imports that escape the repository root (`../../../outside`) stay unresolved (`None`) instead of collapsing to the root package.

### Manifests

- `src/project.rs` parses `package.json` with `nodejs_package_json` (which models `packageManager` and leniently skips invalid optional fields) and parses `deno_package_json` lazily only when `v.other_fields.contains_key("bin")` holds on the parsed manifest (because `nodejs_package_json 0.5.0` omits typed `bin`, while `deno_package_json 0.63.0` models `bin` and both array/object `workspaces` at `lib.rs:664-691` but omits `packageManager`). A `bin` that `deno_package_json` refuses (a string `bin` without `name`) is that manifest's error; the rest of the manifest is still read.
- `SymbolKind` keeps only variants emitted by an active extractor (verified exhaustively by `tests/cli/index.rs` `every_symbol_kind_variant_is_emitted_by_an_extractor`).
