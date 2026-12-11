# ADR-0009: Extraction and import resolution

## Status

Accepted, 2026-12-11.

## Code

`src/lang/js.rs`, `src/lang/tags.rs`, `src/resolve/`, `src/project.rs`

## Context

codemap extracts symbols and imports with upstream parsers (oxc for JS and TS, tree-sitter for Rust, Python and Go) and resolves imports to files. Each rule below follows the language's own reference.

## Decisions

### JavaScript and TypeScript

- There is one resolver per module system, because `import` and `require` match different `exports` conditions (oxc-resolver `README.md`, "ESM" and "CJS"). Both share one cache. The conditions are `import` or `require`, plus `types`; the resolver always matches `default`.
- A file extension that oxc does not accept (oxc accepts lower-case extensions only) makes one unparsed file, not a failed sync.
- oxc sets `is_flow_language` when a JavaScript file whose first comment holds `@flow` has any error (`oxc_parser` 0.162.0, `ParserReturn::is_flow_language`). Such a file is unparsed with the reason `flow`.
- A workspace package is reached through its self-reference, which applies `exports`. The direct subpaths apply only to a package without `exports`: "When the "exports" field is defined, all subpaths of the package are encapsulated and no longer available to importers" (nodejs.org/api/packages.html).

### Rust

- An attribute marks test code when it is a `test` attribute, or `#[cfg(P)]` where `P` holds only when `test` is set: `all()` holds when every part holds, `any()` when one part does (the Rust Reference, "Conditional compilation").
- When the `TAGS_QUERY` of `tree-sitter-rust` captures a method as both `@definition.method` and `@definition.function` on one name span, the method is kept.
- `#[path = "..."]` names the file of the `mod` item on the same line, relative to the source file's directory (the Rust Reference, "The `path` attribute").
- `include_str!`, `include_bytes!` and `include!` read a path relative to the current file. sqlx's file-query macros read a path relative to `CARGO_MANIFEST_DIR` (sqlx 0.9.1, docs.rs "Macros"). Each macro counts when it is named bare or through its own crate only.
- `cargo metadata --no-deps` runs once per workspace, so a broken manifest in one workspace does not fail the others.

### Go

- A test file is a file named `*_test.go` ("'Go test' recompiles each package along with any files with names matching the file pattern "\*\_test.go"", `go help test`); a `Test` function in another file is package code.
- `//go:embed` follows the `embed` package (Go 1.26, `src/embed/embed.go`, "Directives"): a `path.Match` pattern relative to the source file's directory. A pattern may not contain `.`, `..` or empty elements, or begin or end with a slash. A file that the pattern names is embedded whatever its name. A directory that it names embeds every file below it except names that begin with `.` or `_`, unless the pattern has the `all:` prefix.

### Manifests

- A `bin` that the `package.json` reader refuses (a string `bin` without `name`) is that manifest's error; the rest of the manifest is still read.
