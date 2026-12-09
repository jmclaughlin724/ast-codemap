//! SQLite index: WAL mode, one connection per process or MCP call, writes in `BEGIN IMMEDIATE`.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::{
    Connection, OptionalExtension, Transaction, TransactionBehavior,
    types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef},
};

use crate::repo::Lang;

/// Part of the database file name (see `repo::index_path`).
pub const SCHEMA_VERSION: u32 = 3;

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        // rusqlite already sets a 5000 ms busy timeout; set it explicitly because that default may change.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut store = Store { conn };
        let journal: String = store
            .conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .context("reading journal_mode")?;
        if journal != "wal" || store.user_version()? != SCHEMA_VERSION {
            store.initialize(path)?;
        }
        store
            .conn
            .pragma_update(None, "synchronous", "NORMAL")
            .context("setting synchronous = NORMAL")?;
        store
            .conn
            .pragma_update(None, "foreign_keys", "ON")
            .context("setting foreign_keys = ON")?;
        Ok(store)
    }

    /// Switch a new index to WAL (persistent, sqlite.org/wal.html) and create its schema. The two
    /// SessionStart hooks open a new index at the same moment: two connections that both read the
    /// file and then ask for the exclusive lock the switch needs deadlock, so SQLite fails one with
    /// SQLITE_BUSY without calling the busy handler (sqlite.org/c3ref/busy_handler.html). An
    /// exclusive lock on a file beside the index (`std::fs::File::lock`) makes them take turns.
    fn initialize(&mut self, path: &Path) -> Result<()> {
        let lock_path = path.with_extension("lock");
        let lock = std::fs::File::create(&lock_path)
            .with_context(|| format!("creating {}", lock_path.display()))?;
        lock.lock()
            .with_context(|| format!("locking {}", lock_path.display()))?;
        self.conn
            .pragma_update(None, "journal_mode", "WAL")
            .context("setting journal_mode = WAL")?;
        // A write transaction that re-reads `user_version`: a deferred one could fail with
        // SQLITE_BUSY when it upgrades to a write (sqlite.org/lang_transaction.html, "Read
        // transactions versus write transactions").
        self.write(|tx| {
            match tx.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))? {
                0 => {
                    tx.execute_batch(include_str!("schema.sql"))?;
                    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                    Ok(())
                }
                SCHEMA_VERSION => Ok(()),
                other => bail!(
                    "{} has schema version {other}, expected {SCHEMA_VERSION}",
                    path.display()
                ),
            }
        })
        .context("creating the index schema")
    }

    fn user_version(&self) -> Result<u32> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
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

/// How a file depends on another. The stored text form (`static`, `re_export`, ...) is derived by strum.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::EnumString, strum::IntoStaticStr,
)]
#[strum(serialize_all = "snake_case")]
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
    /// Python import resolved by `resolve::python`.
    Python,
    /// Python import that only executes under `if TYPE_CHECKING:`.
    PythonType,
    /// Go package import resolved from `go.mod` / `go.work`.
    Go,
    /// Static file embed/include from code (`include_str!`, `include_bytes!`, `sqlx::query_file*!`, `//go:embed`).
    Include,
    /// Explicit SQL script file include (`psql` `\i`/`\ir`, SQLite `.read`, MySQL `SOURCE`).
    SqlInclude,
    /// Declarative SQL catalog object reference (table, view, function, type, sequence).
    Sql,
}

impl ImportKind {
    /// Edges that execute module code when the importer loads. Type-only imports, dynamic
    /// `import()`, declarative SQL catalog references, and Rust module edges do not form load-time cycles.
    pub fn is_load_time(self) -> bool {
        matches!(
            self,
            ImportKind::Static
                | ImportKind::ReExport
                | ImportKind::Require
                | ImportKind::Python
                | ImportKind::Go
                | ImportKind::Include
                | ImportKind::SqlInclude
        )
    }
}

impl ToSql for ImportKind {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(<&'static str>::from(self)))
    }
}

impl FromSql for ImportKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        value
            .as_str()?
            .parse()
            .map_err(|e| FromSqlError::Other(Box::new(e)))
    }
}

impl ToSql for Lang {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(<&'static str>::from(self)))
    }
}

impl FromSql for Lang {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        value
            .as_str()?
            .parse()
            .map_err(|e| FromSqlError::Other(Box::new(e)))
    }
}

#[cfg(test)]
mod tests {
    use anyhow::bail;

    use super::*;

    #[test]
    fn open_creates_schema_and_round_trips_enums() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(&dir.path().join("i.sqlite3"))?;
        store.write(|tx| {
            tx.execute(
                "INSERT INTO files(path, lang, mtime_ns, size, hash, parsed) VALUES ('a.ts', ?1, 0, 0, x'00', 1)",
                [Lang::TypeScript],
            )?;
            tx.execute(
                "INSERT INTO imports(src, specifier, target, kind, line, external) VALUES (1, './b', 'b.ts', ?1, 1, 0)",
                [ImportKind::Type],
            )?;
            set_meta(tx, "k", "v")?;
            Ok(())
        })?;
        let (lang, kind): (Lang, ImportKind) = store.conn().query_row(
            "SELECT f.lang, i.kind FROM files f JOIN imports i ON i.src = f.id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if (lang, kind) != (Lang::TypeScript, ImportKind::Type) {
            bail!("unexpected (lang, kind): {:?}", (lang, kind));
        }
        if store.meta("k")?.as_deref() != Some("v") {
            bail!("unexpected meta k");
        }
        drop(store);
        let store = Store::open(&dir.path().join("i.sqlite3"))?;
        if store.meta("k")?.as_deref() != Some("v") {
            bail!("reopened store lost meta k");
        }
        Ok(())
    }

    #[test]
    fn trigram_fts_matches_camel_case_substrings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(&dir.path().join("i.sqlite3"))?;
        store.write(|tx| {
            tx.execute(
                "INSERT INTO files(path, lang, mtime_ns, size, hash, parsed) VALUES ('a.ts', 'typescript', 0, 0, x'00', 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO symbols(file_id, name, kind, line, end_line, exported, signature) VALUES (1, 'handleAuthRequest', 'function', 1, 1, 1, '')",
                [],
            )?;
            Ok(())
        })?;
        let n: i64 = store.conn().query_row(
            "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH '\"Auth\"'",
            [],
            |r| r.get(0),
        )?;
        if n != 1 {
            bail!("expected 1 FTS hit, got {n}");
        }
        Ok(())
    }
}
