# ADR-0008: Index storage, sync and concurrency

## Status

Accepted, 2026-12-11.

## Code

`src/store.rs`, `src/inventory.rs`, `src/repo.rs`, `src/graph.rs`, `src/main.rs`

## Context

Several processes write one SQLite index at once: two `SessionStart` hooks, a `FileChanged` hook, the MCP server and the CLI. [`.claude/rules/rust.md`](../../.claude/rules/rust.md) owns the re-read inside `Store::write`, `SCHEMA_VERSION` and the extractor identity of each row.

## Decisions

- The index runs in WAL mode, with one connection per process or MCP call. `Store::write` takes the write lock up front (`BEGIN IMMEDIATE`), because a deferred read that upgrades to a write can fail halfway with `SQLITE_BUSY` (sqlite.org/lang_transaction.html, "Read transactions versus write transactions").
- A new index switches to WAL under an exclusive lock on a file beside the index (`std::fs::File::lock`). Two `SessionStart` hooks open a new index at the same moment, and two connections that ask for the exclusive lock of the switch deadlock; SQLite then fails one with `SQLITE_BUSY` without calling the busy handler (sqlite.org/c3ref/busy_handler.html).
- Cross-process syncs serialize on a separate exclusive `index-vN.sync.lock` file (distinct from `Store::initialize`'s `.lock`) and persist a `sync_dirty` flag in `meta` during Tx1 that is cleared only when the final relink transaction commits; if a previous sync crashed mid-relink, the next sync forces a full relink across all languages instead of leaving orphaned/NULL edges.
- `Store::open_readonly` falls back to SQLite URI `?mode=ro&immutable=1` when the `.codemap/` directory is read-only and the `-wal` file is absent or empty (returning `Ok(None)` if a non-empty `-wal` cannot be safely read immutably).
- Long-running servers (`codemap mcp` and `codemap lsp`) anchor process CWD to a permanent directory (`anchor_server_cwd`) after capturing `default_root`, and `discover_git` in `src/repo.rs` also calls `anchor_server_cwd()` whenever an absolute path is opened under an unlinked CWD, so CLI, hook, MCP, and LSP invocations all survive deleted launch directories.
- `SCHEMA_VERSION` 7 persists `files.go_main` at extraction time so Go entrypoint discovery (`go::main_packages`, `project::manifests`) and `sync_file` manifest lookups (`manifests_from_db`) run from SQLite without re-walking the filesystem or re-parsing `.go` files.
- The busy timeout is set to 5 s explicitly, although rusqlite already uses 5,000 ms, because that default may change.
- A read that spans several queries runs in one read transaction, so it sees one snapshot while another process writes (sqlite.org/isolation.html).
- Slow work runs before the write lock: `cargo metadata`, and JS resolution against the file system. Inside the transaction the pending rows are read again, and only a new or changed row is resolved there. Edges are replaced in the same transaction that reads the rows they come from.
- `main` reads the extractor identity first, once per process, because `std::env::current_exe` returns a path, and the path names a new file once the binary is replaced. A rebuild of the same version then counts as another binary, as `ccache` keys results by default (`compiler_check = mtime`).
- The walk applies the ignore rules of git and ripgrep and the `exclude` patterns of the config. It walks hidden files and skips `.git` by name. `.codemap/` holds a `.gitignore` of `*`, as ruff does for its cache directory (`crates/ruff/src/cache.rs`), and the config's JSON Schema for Taplo's `#:schema` directive.
- A long-running process holds one `Indexer` lock for each sync, because a sync clears the `oxc_resolver` cache that all extractors share, which must not happen while another sync resolves.
- `sync_file` sends a file that is not yet indexed, and a Rust, Python or Go file before its manifest fingerprints are cached, through a full sync, so every ignore rule applies and the importers resolve again.
- A path alias that cannot resolve is reported as an index note. This covers a tsconfig that the resolver cannot load and an `extends` or `references` target that it skips (`TsConfig::diagnostics`, oxc_resolver 11.25.0).
- A directory whose `package.json` lists `jest` in `dependencies` or `devDependencies` is a Jest root, because Jest takes that directory as its `rootDir`.
