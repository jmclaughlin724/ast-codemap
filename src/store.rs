use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
    types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef},
};

use crate::repo::Lang;

pub const SCHEMA_VERSION: u32 = 6;

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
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

    pub fn open_readonly(path: &Path) -> Result<Option<Store>> {
        if !path.is_file() {
            return Ok(None);
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)
            .with_context(|| format!("opening {} read-only", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let store = Store { conn };
        if store.user_version()? != SCHEMA_VERSION {
            return Ok(None);
        }
        Ok(Some(store))
    }

    fn initialize(&mut self, path: &Path) -> Result<()> {
        let lock_path = path.with_extension("lock");
        let lock = std::fs::File::create(&lock_path)
            .with_context(|| format!("creating {}", lock_path.display()))?;
        lock.lock()
            .with_context(|| format!("locking {}", lock_path.display()))?;
        self.conn
            .pragma_update(None, "journal_mode", "WAL")
            .context("setting journal_mode = WAL")?;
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

    pub fn write<T>(&mut self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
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

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    strum::Display,
    strum::EnumIter,
    strum::EnumString,
    strum::IntoStaticStr,
)]
#[strum(serialize_all = "snake_case")]
pub enum ImportKind {
    Static,
    Type,
    ReExport,
    Dynamic,
    Require,
    Mod,
    Use,
    Python,
    PythonType,
    Go,
    Include,
}

impl ImportKind {
    pub fn is_load_time(self) -> bool {
        matches!(
            self,
            ImportKind::Static
                | ImportKind::ReExport
                | ImportKind::Require
                | ImportKind::Python
                | ImportKind::Go
                | ImportKind::Include
        )
    }

    pub fn propagates(self) -> bool {
        self != ImportKind::Mod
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
        if get_meta(store.conn(), "k")?.as_deref() != Some("v") {
            bail!("unexpected meta k");
        }
        drop(store);
        let store = Store::open(&dir.path().join("i.sqlite3"))?;
        if get_meta(store.conn(), "k")?.as_deref() != Some("v") {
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
