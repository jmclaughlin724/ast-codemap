//! SQLite index: WAL mode, one connection per process or MCP call, writes in `BEGIN IMMEDIATE`.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::{
    Connection, OptionalExtension, Transaction, TransactionBehavior,
    types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef},
};

use crate::repo::Lang;

/// Part of the database file name (see `repo::index_path`).
pub const SCHEMA_VERSION: u32 = 1;

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        // rusqlite already sets a 5000 ms busy timeout; set it explicitly because that default may change.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version != 0 && version != SCHEMA_VERSION {
            bail!(
                "{} has schema version {version}, expected {SCHEMA_VERSION}",
                path.display()
            );
        }
        if version == 0 {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        Ok(Store { conn })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Run `f` in a write transaction that takes the write lock up front, so it never fails
    /// halfway when another process writes first (a deferred read upgraded to a write can).
    pub fn write<T>(&mut self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        get_meta(&self.conn, key)
    }
}

pub fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

pub fn set_meta(tx: &Transaction<'_>, key: &str, value: &str) -> Result<()> {
    tx.execute("INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [key, value])?;
    Ok(())
}

pub fn delete_meta(tx: &Transaction<'_>, key: &str) -> Result<()> {
    tx.execute("DELETE FROM meta WHERE key = ?1", [key])?;
    Ok(())
}

/// How a file depends on another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImportKind {
    /// ES module `import` that loads values.
    Static,
    /// `import type` / `export type ... from` only.
    Type,
    /// `export ... from`.
    ReExport,
    /// `import()` with a literal specifier.
    Dynamic,
    /// CommonJS `require()` with a literal specifier.
    Require,
    /// Rust `mod name;` file module.
    Mod,
    /// Rust `use` path.
    Use,
    /// Python import resolved by `ruff analyze graph`.
    Python,
}

impl ImportKind {
    const ALL: [ImportKind; 8] = [
        ImportKind::Static,
        ImportKind::Type,
        ImportKind::ReExport,
        ImportKind::Dynamic,
        ImportKind::Require,
        ImportKind::Mod,
        ImportKind::Use,
        ImportKind::Python,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ImportKind::Static => "static",
            ImportKind::Type => "type",
            ImportKind::ReExport => "reexport",
            ImportKind::Dynamic => "dynamic",
            ImportKind::Require => "require",
            ImportKind::Mod => "mod",
            ImportKind::Use => "use",
            ImportKind::Python => "python",
        }
    }

    /// Edges that execute module code when the importer loads. Type-only imports and dynamic
    /// `import()` are not load-time dependencies, and Rust module edges point both ways by design.
    pub fn is_load_time(self) -> bool {
        matches!(
            self,
            ImportKind::Static | ImportKind::ReExport | ImportKind::Require | ImportKind::Python
        )
    }
}

impl ToSql for ImportKind {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(self.as_str()))
    }
}

impl FromSql for ImportKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let s = value.as_str()?;
        ImportKind::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| FromSqlError::Other(format!("unknown import kind {s:?}").into()))
    }
}

impl ToSql for Lang {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(self.as_str()))
    }
}

impl FromSql for Lang {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let s = value.as_str()?;
        Lang::parse(s).ok_or_else(|| FromSqlError::Other(format!("unknown language {s:?}").into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_creates_schema_and_round_trips_enums() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("i.sqlite3")).unwrap();
        store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO files(path, lang, mtime_ns, size, hash, parsed) VALUES ('a.ts', ?1, 0, 0, x'00', 1)",
                    [Lang::TypeScript],
                )?;
                tx.execute("INSERT INTO imports(src, specifier, target, kind, line, external) VALUES (1, './b', 'b.ts', ?1, 1, 0)", [ImportKind::Type])?;
                set_meta(tx, "k", "v")?;
                Ok(())
            })
            .unwrap();
        let (lang, kind): (Lang, ImportKind) = store
            .conn()
            .query_row(
                "SELECT f.lang, i.kind FROM files f JOIN imports i ON i.src = f.id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((lang, kind), (Lang::TypeScript, ImportKind::Type));
        assert_eq!(store.meta("k").unwrap().as_deref(), Some("v"));
        drop(store);
        // Reopening an existing index keeps it.
        let store = Store::open(&dir.path().join("i.sqlite3")).unwrap();
        assert_eq!(store.meta("k").unwrap().as_deref(), Some("v"));
    }

    #[test]
    fn trigram_fts_matches_camel_case_substrings() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("i.sqlite3")).unwrap();
        store
            .write(|tx| {
                tx.execute("INSERT INTO files(path, lang, mtime_ns, size, hash, parsed) VALUES ('a.ts', 'typescript', 0, 0, x'00', 1)", [])?;
                tx.execute(
                    "INSERT INTO symbols(file_id, name, kind, line, end_line, exported, signature) VALUES (1, 'handleAuthRequest', 'function', 1, 1, 1, '')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        let n: i64 = store
            .conn()
            .query_row(
                "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH '\"Auth\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
    }
}
