-- codemap index schema. The schema version is part of the database file name, so a new
-- version starts a new cache file instead of migrating one.

CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS files (
    id              INTEGER PRIMARY KEY,
    path            TEXT NOT NULL UNIQUE,   -- work-tree relative, '/'-separated
    lang            TEXT,                   -- NULL for tracked non-AST work-tree files
    mtime_ns        INTEGER NOT NULL,
    size            INTEGER NOT NULL,
    hash            BLOB NOT NULL,          -- blake3 of the content (empty for non-AST files)
    parsed          INTEGER NOT NULL,       -- 0 when the file is not UTF-8 or the parser gave up
    unparsed_reason TEXT,                   -- why parsed = 0 (non-utf8, flow, syntax error)
    generated       INTEGER NOT NULL DEFAULT 0, -- linguist-generated / linguist-vendored
    has_tests       INTEGER NOT NULL DEFAULT 0, -- inline unit tests (e.g. Rust #[cfg(test)])
    package         TEXT,                   -- manifest (package.json, Cargo.toml, ...) that owns the file
    extractor       TEXT                    -- identity of the codemap binary that extracted the row (NULL for non-AST files)
) STRICT;
CREATE INDEX IF NOT EXISTS files_lang ON files(lang);

-- Statements the parser rejected in a file whose other statements parsed (SQL).
CREATE TABLE IF NOT EXISTS parse_errors (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    line    INTEGER NOT NULL,         -- 1-based line the rejected statement starts on
    reason  TEXT NOT NULL             -- the parser's error message
) STRICT;
CREATE INDEX IF NOT EXISTS parse_errors_file ON parse_errors(file_id);

CREATE TABLE IF NOT EXISTS symbols (
    id        INTEGER PRIMARY KEY,
    file_id   INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    name      TEXT NOT NULL,
    kind      TEXT NOT NULL,
    line      INTEGER NOT NULL,
    end_line  INTEGER NOT NULL,
    exported  INTEGER NOT NULL,
    signature TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS symbols_file ON symbols(file_id);
CREATE INDEX IF NOT EXISTS symbols_name ON symbols(name);

CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(
    name, content = 'symbols', content_rowid = 'id', tokenize = 'trigram'
);
CREATE TRIGGER symbols_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_fts(rowid, name) VALUES (new.id, new.name);
END;
CREATE TRIGGER symbols_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name) VALUES ('delete', old.id, old.name);
END;

-- TypeScript declaration skeleton from oxc isolated declarations.
CREATE TABLE IF NOT EXISTS skeletons (
    file_id INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    text    TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS imports (
    src       INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    specifier TEXT NOT NULL,
    target    TEXT,                   -- resolved work-tree path, NULL when unresolved or external
    kind      TEXT NOT NULL,
    line      INTEGER NOT NULL,
    external  INTEGER NOT NULL,       -- 1 for packages outside the work tree
    weight    INTEGER NOT NULL DEFAULT 1, -- imported/re-exported symbol count (min 1)
    symbols   TEXT NOT NULL DEFAULT ''    -- newline-joined imported/re-exported names, or '*'
) STRICT;
CREATE INDEX IF NOT EXISTS imports_src ON imports(src);
CREATE INDEX IF NOT EXISTS imports_target ON imports(target);

-- Raw Rust module declarations, use trees, qualified paths, and CARGO_BIN_EXE_ references;
-- resolved into `imports` by resolve::rust.
CREATE TABLE IF NOT EXISTS rust_items (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    kind    TEXT NOT NULL,            -- RustItemKind ('mod', 'mod_path', 'use', 'path', 'bin_exe', 'include', 'manifest_include')
    inline  TEXT NOT NULL,            -- enclosing inline modules, '::'-joined ('' at file level)
    text    TEXT NOT NULL,
    line    INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS rust_items_file ON rust_items(file_id);

-- Raw Python import statements; resolved into `imports` by resolve::python.
CREATE TABLE IF NOT EXISTS python_items (
    file_id   INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    module    TEXT NOT NULL,          -- dotted module path ('' for `from . import x`)
    names     TEXT NOT NULL,          -- newline-joined imported names ('*' for wildcard, '' for plain import)
    level     INTEGER NOT NULL,       -- 0 for absolute, >=1 for relative leading dots
    type_only INTEGER NOT NULL,       -- 1 when inside `if TYPE_CHECKING:`
    line      INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS python_items_file ON python_items(file_id);

-- Raw Go import specs and `//go:embed` patterns; resolved into `imports` by resolve::go.
CREATE TABLE IF NOT EXISTS go_items (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    path    TEXT NOT NULL,            -- import string literal or embed pattern
    embed   INTEGER NOT NULL DEFAULT 0, -- 1 for `//go:embed`, 0 for `import`
    line    INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS go_items_file ON go_items(file_id);

-- Raw SQL catalog definitions, catalog object references, and script file includes;
-- resolved into `imports` by resolve::sql.
CREATE TABLE IF NOT EXISTS sql_items (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    kind    TEXT NOT NULL,            -- SqlItemKind: 'def' or 'ref'
    schema  TEXT NOT NULL,            -- normalized lowercase schema qualifier ('' when unqualified)
    name    TEXT NOT NULL,            -- normalized object name, or raw include path for include_*
    line    INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS sql_items_file ON sql_items(file_id);

-- Commit history (code-maat metrics). Paths are history paths, not file ids.
CREATE TABLE IF NOT EXISTS file_revs (
    path       TEXT PRIMARY KEY,
    revs       INTEGER NOT NULL,      -- non-merge commits touching the file
    small_revs INTEGER NOT NULL       -- of those, commits within max_changeset_size
) STRICT;
CREATE TABLE IF NOT EXISTS author_revs (
    path   TEXT NOT NULL,
    author TEXT NOT NULL,
    revs   INTEGER NOT NULL,
    PRIMARY KEY (path, author)
) STRICT;
CREATE TABLE IF NOT EXISTS pair_revs (
    a      TEXT NOT NULL,             -- a < b
    b      TEXT NOT NULL,
    shared INTEGER NOT NULL,
    PRIMARY KEY (a, b)
) STRICT;
CREATE INDEX IF NOT EXISTS pair_revs_b ON pair_revs(b);

-- Files a PreToolUse note was already given for, per Claude Code session.
CREATE TABLE IF NOT EXISTS hook_seen (
    session_id   TEXT NOT NULL,
    path         TEXT NOT NULL,
    with_history INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (session_id, path)
) STRICT;
