CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS files (
    id              INTEGER PRIMARY KEY,
    path            TEXT NOT NULL UNIQUE,
    lang            TEXT,
    mtime_ns        INTEGER NOT NULL,
    size            INTEGER NOT NULL,
    hash            BLOB NOT NULL,
    parsed          INTEGER NOT NULL,
    unparsed_reason TEXT,
    generated       INTEGER NOT NULL DEFAULT 0,
    has_tests       INTEGER NOT NULL DEFAULT 0,
    go_main         INTEGER NOT NULL DEFAULT 0,
    package         TEXT,
    extractor       TEXT
) STRICT;
CREATE INDEX IF NOT EXISTS files_lang ON files(lang);

CREATE TABLE IF NOT EXISTS parse_errors (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    line    INTEGER NOT NULL,
    reason  TEXT NOT NULL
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
    test_only INTEGER NOT NULL DEFAULT 0,
    signature TEXT NOT NULL,
    body_hash TEXT NOT NULL DEFAULT ''
) STRICT;
CREATE INDEX IF NOT EXISTS symbols_file ON symbols(file_id);
CREATE INDEX IF NOT EXISTS symbols_name ON symbols(name);
CREATE INDEX IF NOT EXISTS symbols_exported_nocase ON symbols(name COLLATE NOCASE) WHERE exported = 1;
CREATE INDEX IF NOT EXISTS symbols_body_hash ON symbols(body_hash) WHERE body_hash != '';

CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(
    name, content = 'symbols', content_rowid = 'id', tokenize = 'trigram'
);
CREATE TRIGGER symbols_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_fts(rowid, name) VALUES (new.id, new.name);
END;
CREATE TRIGGER symbols_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name) VALUES ('delete', old.id, old.name);
END;

CREATE TABLE IF NOT EXISTS skeletons (
    file_id INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    text    TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS imports (
    src       INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    specifier TEXT NOT NULL,
    target    TEXT,
    kind      TEXT NOT NULL,
    line      INTEGER NOT NULL,
    external  INTEGER NOT NULL,
    weight    INTEGER NOT NULL DEFAULT 1,
    symbols   TEXT NOT NULL DEFAULT ''
) STRICT;
CREATE INDEX IF NOT EXISTS imports_src ON imports(src);
CREATE INDEX IF NOT EXISTS imports_target ON imports(target);

CREATE TABLE IF NOT EXISTS rust_items (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    kind    TEXT NOT NULL,
    inline  TEXT NOT NULL,
    text    TEXT NOT NULL,
    line    INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS rust_items_file ON rust_items(file_id);

CREATE TABLE IF NOT EXISTS python_items (
    file_id   INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    module    TEXT NOT NULL,
    names     TEXT NOT NULL,
    level     INTEGER NOT NULL,
    type_only INTEGER NOT NULL,
    line      INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS python_items_file ON python_items(file_id);

CREATE TABLE IF NOT EXISTS go_items (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    path    TEXT NOT NULL,
    embed   INTEGER NOT NULL DEFAULT 0,
    line    INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS go_items_file ON go_items(file_id);

CREATE TABLE IF NOT EXISTS indirections (
    file_id   INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    kind      TEXT NOT NULL,
    name      TEXT NOT NULL,
    specifier TEXT NOT NULL,
    line      INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS indirections_file ON indirections(file_id);

CREATE TABLE IF NOT EXISTS forwarders (
    file_id   INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    name      TEXT NOT NULL,
    line      INTEGER NOT NULL,
    callee    TEXT NOT NULL,
    specifier TEXT
) STRICT;
CREATE INDEX IF NOT EXISTS forwarders_file ON forwarders(file_id);

CREATE TABLE IF NOT EXISTS import_bindings (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    name    TEXT NOT NULL,
    origin  TEXT NOT NULL,
    line    INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS import_bindings_file ON import_bindings(file_id, name);

CREATE TABLE IF NOT EXISTS file_revs (
    path       TEXT PRIMARY KEY,
    revs       INTEGER NOT NULL,
    small_revs INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS author_revs (
    path   TEXT NOT NULL,
    author TEXT NOT NULL,
    revs   INTEGER NOT NULL,
    PRIMARY KEY (path, author)
) STRICT;
CREATE TABLE IF NOT EXISTS pair_revs (
    a      TEXT NOT NULL,
    b      TEXT NOT NULL,
    shared INTEGER NOT NULL,
    PRIMARY KEY (a, b)
) STRICT;
CREATE INDEX IF NOT EXISTS pair_revs_b ON pair_revs(b);

CREATE TABLE IF NOT EXISTS hook_seen (
    session_id   TEXT NOT NULL,
    path         TEXT NOT NULL,
    with_history INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (session_id, path)
) STRICT;
